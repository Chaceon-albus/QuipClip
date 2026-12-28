# 087. Let a preset choose the streams that the export dialog starts with

- Status: Accepted
- Date: 2026-12-19
- Deciders: capric98
- Amends: ADR 013, ADR 036, ADR 040, ADR 080
- Amended by: ADR 109

## Context

ADR 036 gives the export setup step two switches: one for the video and one for the audio.
Both switches are on at the start of each session and after each change of the media. The user
can turn one switch off, but not both. ADR 036 made this choice a control of the export dialog,
and not a field of the preset. Nothing stores the choice.

The user asked for a preset setting that selects the video only or the audio only. The user
chose these points:

- The setting is a default. The export dialog starts with the streams of the preset. The user
  can change the switches before the export.
- A preset that does not export a stream by default still holds all the settings of that
  stream. When the user turns that stream on in the dialog, the export encodes the stream with
  those settings. For the audio, the Copy switch of ADR 048 can still replace the encode.

The backend already exports each of the three choices, and the request carries the choice in
its `streams` field (ADR 036). This record therefore changes no command line, no plan, and no
check of an export.

v0.2.2 writes settings schema version 4, and its `Preset` refuses an unknown key (ADR 040, ADR
080).

## Decision

### The preset field

A preset has the field `defaultStreams`. Its values are the three values of the `streams`
field of the export request (ADR 036): `videoAndAudio`, `videoOnly` and `audioOnly`. The field
holds one value and not two booleans, so a preset cannot hold a default with both streams off.

- An absent key reads as `videoAndAudio`. A save always writes the key, as a string.
- Rust uses the enum `ExportStreams` for the field. A function on the field gives the value for
  an absent key. `ExportStreams` gets no `Default`, so the `streams` field of the export request
  stays required.
- A read refuses an unknown string, as it does for the other closed sets of a preset, such as
  `container` and `audioChannels` (ADR 013). Like the reader of those sets, the derived reader of
  serde also takes the object form with one key, such as `{"audioOnly": null}`. This record does
  not change that reader.
- Rust checks the field wherever it reads a preset: in the settings file, and in the requests of
  an export, of a preset test (ADR 041), and of a loudness measurement (ADR 061). Each of those
  requests carries the whole preset (ADR 024).
- No plan and no command reads the field. The export plan reads the `streams` field of the
  request, which the setup step resolved (ADR 036). The two values can differ. For example, an
  `audioOnly` preset with the video switch turned on sends `defaultStreams: "audioOnly"` in the
  preset and `streams: "videoAndAudio"` in the request.
- The fingerprint of a preset test does not include the field. The test still encodes the video
  and the audio, because the dialog can turn on a stream that the preset does not export by
  default.
- A new preset has `videoAndAudio`. A duplicate keeps the default of the preset that it copies.
  Each seed has `videoAndAudio`. The restore action of ADR 013 therefore sets `videoAndAudio` on
  a seed again.
- A preset holds the settings of both streams, whatever its default. Rust and the editor check
  those settings as before. The editor does not clear the settings of a stream when the user
  changes the default.

### Schema version 5

v0.2.2 writes schema version 4, and its `Preset` refuses an unknown key. So
`CURRENT_SCHEMA_VERSION` is 5. ADR 040 states this rule.

- A load of a version 1, 2, 3 or 4 file gives `videoAndAudio`, and it writes nothing. The next
  save writes version 5 at the next revision.
- The permissive reader of the FFmpeg path reads all five versions.
- v0.2.2 and each earlier release read a version 5 file as a later version, and they do not
  replace it (ADR 013).

### The switches of the setup step

The store of the stream choice (ADR 036) keeps the default that the two switches started from:
the id of the preset and its `defaultStreams`. This record calls that pair the streams basis. The
streams basis follows the rules of the Adjust basis of ADR 080. The two bases are independent.

- The step resolves one effective choice from the store and the streams basis of the shown
  preset. When the store holds that basis, the effective choice is the choice of the store.
  Otherwise, it is the default of the preset.
- The effective choice drives every part of the step that reads the streams: the switches, the
  summary, the Copy switch (ADR 048), the blocker, the measurement of Adjust (ADR 061), the size
  estimate, and the request. So no part of the step reads the choice of an earlier preset before
  the store takes the new default.
- When the setup step shows a preset whose streams basis the store does not hold, the step gives
  the basis to the store, and the store sets its choice to the default of that preset.
- The store gets a new streams basis for the first preset after a change of the media, for
  another preset, and for a changed default of the same preset.
- A turn of a switch applies to the effective choice. The step gives the streams basis of the
  shown preset with the turn, as it does for Adjust (ADR 080). So a turn before the store took
  the default starts from that default, and the store records the basis. At least one switch
  stays on.
- A turn of a switch by the user stays until the store gets a new streams basis. A later opening
  of the dialog with the same preset keeps the turn.
- The step compares the basis only while it shows the preset. A default that changes and then
  changes back while the dialog is closed therefore keeps the turn of the user.
- A change of the media turns both switches on and clears the streams basis, as ADR 036 states.
  The next preset then gives its default.
- A changed `adjustAudioGainByDefault` does not change the switches. A changed `defaultStreams`
  does not change the Adjust switch. Another preset gives both of its defaults.

While the save panel is open, the step gives no basis to the store, and the switches show the
choice of the store (ADR 036, ADR 080). The request carries the streams that the step showed when
the user chose Export. An import that ends while the save panel is open makes a new media object,
and the store then resets (ADR 036). The switches then show both streams until the panel closes,
but the request keeps its streams. The Adjust switch of ADR 080 has the same limit. This record
does not change it.

The select of presets in the setup step marks a preset whose encoders this machine does not list
(`presentSetupEncoderMark`). The mark weighs only the encoders of the streams that the export
writes. For the shown preset, the mark reads the effective choice. For each other preset, the
mark reads the default of that preset, because the step applies that default when the user
selects the preset. Each mark applies the rule for sources without audio below.

These rules of ADR 036, ADR 048 and ADR 053 do not change:

- At least one switch stays on.
- When the sources of the export have no audio stream, the export writes the video only, and
  both switches are locked (ADR 036, ADR 053). A preset with `audioOnly` therefore exports the
  video of such sources, with the video settings of the preset. The locked switches show the
  reason.
- (Added on 2026-12-27.) An export of audio sources writes the audio only, and both switches are
  locked, whatever the default of the preset is (ADR 109).
- The backend still refuses an audio-only export of a source whose audio stream holds no packets
  (ADR 036). The user then turns the video on. (Added on 2026-12-27: for an audio source, the user
  chooses another audio track, ADR 109.)
- The Container row, the size estimate, the blocker and the marks of the encoders of the summary
  follow the effective choice.
- The Copy switch keeps its choice across a change of the preset (ADR 048), unless an Adjust
  default that is on turns it off (ADR 080). A user who turned Copy on, then selects a
  `videoOnly` preset with that default off and turns the audio on, asks for a copy of the audio
  when the step offers the copy. The Copy switch then shows on, at the end of the Encoder row of
  the Audio group. The backend encodes the audio with the preset when it cannot copy it (ADR
  048).

The rules of ADR 061 and ADR 080 for Adjust do not change. With `videoOnly`, the Gain row does
not show and Adjust measures nothing, also when `adjustAudioGainByDefault` is true. When the user
turns the audio on, Adjust applies as ADR 080 states.

### The editor

The General group of the preset editor gets a select after the Container field. Its label is
"Default Streams" ("默认导出内容"). Its options are "Video and Audio" ("视频和音频"), "Video
Only" ("仅视频") and "Audio Only" ("仅音频"). A hint under it says that the export dialog selects
these streams for the preset, and that the user can change them there.

When the default does not export a stream, the group of that stream stays, and its fields stay
editable. A note at the top of the group says that the preset does not export that stream by
default. The note also says that the export encodes the stream with these settings when the user
turns on the switch of that stream in the export dialog. The note of the audio excepts a copy of
the source audio (ADR 048). The switches have no visible label. They
sit at the end of the "Video" and "Audio" headings of the summary, so the note names the heading.

The editor still refuses MOV with FLAC or Opus (ADR 023), also for a preset with `audioOnly`,
because the dialog can turn the video on.

The interface text:

| Key | English | Simplified Chinese |
| --- | --- | --- |
| `settings.preset.defaultStreamsLabel` | Default Streams | 默认导出内容 |
| `settings.preset.defaultStreamsVideoAndAudio` | Video and Audio | 视频和音频 |
| `settings.preset.defaultStreamsVideoOnly` | Video Only | 仅视频 |
| `settings.preset.defaultStreamsAudioOnly` | Audio Only | 仅音频 |
| `settings.preset.defaultStreamsHint` | The export dialog selects these streams for this preset. You can change them in the dialog before you export. | 导出对话框会为此预设预先选择这些流。导出前，仍可在对话框中更改。 |
| `settings.preset.videoOffByDefault` | This preset does not export video by default. If you turn on the switch next to “Video” in the export dialog, the export encodes the video with these settings. | 此预设默认不导出视频。如果在导出对话框中打开“视频”旁的开关，导出会按以下设置编码视频。 |
| `settings.preset.audioOffByDefault` | This preset does not export audio by default. If you turn on the switch next to “Audio” in the export dialog, the export encodes the audio with these settings, unless it copies the source audio. | 此预设默认不导出音频。如果在导出对话框中打开“音频”旁的开关，除直接复制源音频外，导出会按以下设置编码音频。 |

## Rejected alternatives

- **A preset that fixes the streams, with locked switches.** The user chose a default that the
  dialog can change.
- **Two booleans.** They can hold a default with both streams off, which ADR 036 does not allow.
- **No settings for a stream that the default turns off.** The export then needs other settings
  when the user turns that stream on. The user could not see or change them in the editor, and
  the checks of Rust and the preset test would depend on the default.
- **A default that applies at each opening of the dialog.** A turn by the user would then not
  last. ADR 080 rejected this for the Adjust switch, and this record follows ADR 080.
- **Refuse an `audioOnly` export of sources without audio.** ADR 036 already resolves such an
  export to the video only, with locked switches that show the reason.
- **Turn Copy off when the store takes a `videoOnly` default.** ADR 048 keeps the choice of Copy
  while the step does not offer it, and the switch shows the choice when the audio is on again.
  This record keeps that rule.

## Consequences

- A user who installs v0.2.2 or an earlier release after a save cannot read the settings file.
  The old release reports a later version and keeps the file.
- A preset with `audioOnly` still needs video settings that Rust and the editor accept. The
  preset test still encodes its video, so a video encoder that fails on this machine fails the
  test of such a preset.
- A change of the preset in the setup step, or of the default of the shown preset, sets the
  switches to the new default. It discards a turn of the switches by the user.
- New tests: the read of a version 4 file, the field in Rust and in the interface, the rule of the
  store for the streams basis, the effective choice before the store takes the default, the marks
  of the preset select, the editor control, and the parity of the field values with
  `ExportStreams`.
