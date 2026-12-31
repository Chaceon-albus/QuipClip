# QuipClip

<img src="src/assets/brand/app-icon.svg" alt="" width="96" align="right">

English | [简体中文](README.zh-CN.md)

Mark in and out points on a video, then export the marked segments joined in order.

QuipClip is a small video editor for Windows and macOS. It does one job. You open a video,
you mark the parts you want, and you export them as one file. There is one track and there
are no effects.

## Status

QuipClip is at an early stage.

QuipClip can do these things:

- Open a video, play it, and move one frame forward or back.
- Put several videos one after another on the timeline.
- Open audio files, mark segments in them, and export the audio.
- Preview FLV, MPEG-TS, and MKV files.
- Mark segments on the presentation timestamps (PTS) of the source videos.
- Change segments on the timeline. You can drag a segment edge, split a segment, and undo
  an edit.
- Give a segment a name, and change the order in which the export joins the segments.
- Export only the segments that you select.
- Play the segments of the export in the preview, one after another, or only the joins
  between them.
- Choose the audio track of a video file that has two or more. This does not apply to an FLV
  file.
- Save one frame as a PNG image.
- Save your work as a project file, and open it again.
- Export the segments with a preset. The output can hold the video and the audio, the
  video only, or the audio only. An export of one segment can copy the source audio.
- Add an export to a queue while another export runs.
- Measure the loudness and the true peak of the audio of an export before it starts.
  QuipClip then fills a gain for a target true peak of -1.0 dBTP.
- Recognize the speech of a video in Chinese, English or Japanese. QuipClip shows the
  subtitles in the preview and in a list, and saves them as an SRT or JSON file.
- Import subtitles from an SRT file, or from a JSON file that QuipClip saved.
- Correct the text of a subtitle, or delete a subtitle.
- Find `ffmpeg`, and test which encoders work on your machine.
- Download `ffmpeg` after you agree, when QuipClip finds none.
- Show the interface in English or Simplified Chinese, with a light or a dark theme.

QuipClip cannot do these things yet:

- Put videos and audio files into one project.
- Preview AVI or WMV files, or a video in a codec that the system web view cannot decode.
  On Windows, install the HEVC Video Extensions from the Microsoft Store to preview HEVC.

## Install

Download QuipClip from the
[releases page](https://github.com/Chaceon-albus/QuipClip/releases).

This file describes the `main` branch. The newest release can be older than `main`, and
then some features and keys in this file are missing from it.

| System                 | Bundle                             |
| ---------------------- | ---------------------------------- |
| macOS on Apple silicon | `QuipClip_<version>_aarch64.dmg`   |
| Windows x64, installer | `QuipClip_<version>_x64-setup.exe` |

There is no bundle for a Mac with an Intel processor.

Releases 0.2.1 and earlier also have an MSI package for Windows. If you installed QuipClip
from an MSI package, the installer of a later release finds that copy and removes it
first. Windows can ask for administrator rights for this step. Your settings and the
downloaded `ffmpeg` stay.

The bundles have no signature from a developer identity. On Windows, SmartScreen shows a
warning at the first start. macOS blocks the first start. To allow it:

1. Open **System Settings**.
2. Open **Privacy & Security**.
3. Click **Open Anyway**.

## ffmpeg

QuipClip does not bundle `ffmpeg`. It needs `ffmpeg` and `ffprobe` in the same folder. It
cannot open a video or an audio file without them.

When QuipClip finds no `ffmpeg`, the FFmpeg tab of Settings shows **Download FFmpeg…**. A
dialog then shows the version, the source, the license, the size, and the folder. When you
agree, QuipClip downloads a pinned build and checks its size and its SHA-256. Then it puts the
two programs in the `bin` folder in the local data folder. Each QuipClip release pins one
build for each system:

- Windows x64: the full build from [Gyan](https://github.com/GyanD/codexffmpeg), a download
  of about 250 MB.
- macOS on Apple silicon: the build from [martin-riedl.de](https://ffmpeg.martin-riedl.de).

The two builds use the GPL, version 3 or later. They do not have the `libfdk_aac` encoder.

You can also install `ffmpeg` yourself:

- macOS, with [Homebrew](https://brew.sh): `brew install ffmpeg`. After the install, click
  **Check Again** in Settings.
- Windows, in PowerShell or Command Prompt:
  `winget install -e --id Gyan.FFmpeg --source winget`. After the install, quit QuipClip,
  and open it again from the Start menu.

QuipClip searches for the programs in this order:

1. A path you set in Settings.
2. Your `PATH`. On macOS, QuipClip also searches `/opt/homebrew/bin` and `/usr/local/bin`.
   Then it searches the folders of the Homebrew `ffmpeg-full` formula:
   `/opt/homebrew/opt/ffmpeg-full/bin` and `/usr/local/opt/ffmpeg-full/bin`.
3. The `bin` folder in the application data folder:
   - Windows: `%APPDATA%\io.github.capric98.quipclip\bin`
   - macOS: `~/Library/Application Support/io.github.capric98.quipclip/bin`
4. The `bin` folder in the local data folder, where the download puts the programs:
   - Windows: `%LOCALAPPDATA%\io.github.capric98.quipclip\bin`
   - macOS: the folder of step 3

## Use

1. Open a video. Press `Cmd+O` on macOS or `Ctrl+O` on Windows, or drop the file on the
   window. Open or drop more videos to add them to the timeline.
2. Go to the first frame that you want to keep. Press `I`.
3. Go to the frame after the last frame that you want to keep. Press `O`. The Out frame is
   not in the segment.
4. Press `Esc` to finish the segment. Then mark the next segment.
5. Press `Cmd+E` or `Ctrl+E`.
6. Select a preset and the streams.
7. Click **Export…**, and select where to save the file.

You can also open audio files. QuipClip takes M4A, MP3, WAV, FLAC, AAC, Ogg, Opus, WMA, MKA and
AIFF files. A project has videos or audio files, not both. The instructions in this file also
apply to audio files, except those for the picture.

An audio file has no frames. The keys that move one frame move 10 milliseconds in an audio
file, and the timecode shows milliseconds. QuipClip makes the waveform of an audio file
automatically. The export writes only audio, into an M4A or an MKA file, and you cannot change
its streams.

For a video, the preset sets the streams that the export dialog selects first: the video and
the audio, the video only, or the audio only. To change this default, set **Default Streams**
in the preset in Settings. You can change the streams in the export dialog before you click
**Export…**. When you turn on a stream that the preset does not export by default, the export
uses the settings of the preset for that stream. A copy of the source audio uses none of these
settings.

The "Gain" row shows when the export writes audio and **Copy audio** is off. To adjust the
gain of the audio, set **Adjust** to on before you click **Export…**. The switch is at the end
of the "Gain" row. QuipClip then measures the integrated loudness (I) and the true peak (TP) of
the audio of the export, and shows them on the "Measured" line. While **Adjust** is on,
**Copy audio** stays off. A preset can set **Adjust** to on by default. The built-in preset
"H.264 FLAC MKV" does this. It writes H.264 video and 24-bit FLAC audio into an MKV file.

When the measurement ends, QuipClip fills the gain in the "Gain" row. When the true peak is at
-1.0 dBTP or lower, the filled gain is 0.0 dB. Otherwise, the filled gain lowers the true peak
to -1.0 dBTP, and it is never below -20.0 dB. If the measurement fails, the row keeps the gain
of the preset.

You can change the gain. The "After gain" line adds the gain to the measured values. The
encoder of the export can raise the true peak of the file above the value on that line. You
cannot export while the measurement runs or while the gain is not valid. To export at once,
set **Adjust** to off.

QuipClip numbers the segments in the order that you mark them. A split puts the right half
directly after the left half. The export joins the segments in the order of their numbers,
not in the order of their positions on the timeline.

When the export has two or more segments, you can change that order. Click the segment count
at the left of the track, or press `Cmd+Shift+E`. The Export Order dialog lists the segments
in the order of the export. Drag a row to move it. You can also put the focus on a row and
press `Alt` (`Option` on macOS) with `↑` or `↓`. **Sort by Timeline Position** puts the rows in
the order of the timeline. Click **Apply** to keep the new order.

To give a segment a name, right-click the segment and select **Rename…**, or select the
segment and press `F2`. The name shows in the Export Order dialog. It also shows on the
segment when the segment has room for it. The export does not write the name into the file.

To export only one segment, click the segment to select only that segment. Then right-click it
and select **Export Segment…**. To export only some of the segments, click the first of them.
Then `Cmd`-click each of the others (`Ctrl`-click on Windows), right-click one of the selected
segments, and select **Export N Segments…**. The export then joins only the selected segments,
in the export order. With **Export Segment…**, the save dialog proposes a file name that has the
number of the segment. The file name can also have the name of the segment, changed where a
file name needs it. For a file for each segment, use **Export Segment…** one time for each
segment. If the export dialog shows an export in progress, click **Run in Background** before
you right-click a segment.

To see what an export of all the segments will contain, press `P`, or click the Play Program
button. It is at the right of the Step Forward One Frame button below the preview. QuipClip
plays the segments one after another, in the export order. It starts at the segment that `/`
plays: the selected segment, or the segment at the playhead. When there is no such segment, it
starts at the first segment of the export.

To play only the joins, press `Shift+P`, or hold `Shift` and click the button. At each join,
QuipClip plays up to 2 seconds from the end of one segment, and then up to 2 seconds from the
start of the next segment. A short segment between two joins plays one time. The joins need
two or more segments. When the start segment is the last segment of the export, the joins
start at the first segment.

While the program plays, the tooltip of the button shows the number of the part that plays and
the count of the parts. Between two parts, the preview pauses for a moment while it goes to
the next part. The pause can be longer when the next part is in a different video. The export
has no such pause.

To stop the program, press `Space`, or click the Pause button or the Play Program button. `P`
and `Shift+P` start it again. A seek and a frame step also stop it. So does each edit that
changes what the export contains: when you add, split or delete a segment, drag a segment
edge, change the export order, or add or remove a video. The program always has all the
segments, also when you selected only some of them. It does not follow **Export N
Segments…**. `P` and `Shift+P` do nothing while a menu or a dialog is open, while you drag on
the timeline, and while you hold the Step Back One Frame or the Step Forward One Frame button.

To save one frame as a PNG image, go to the frame and press `Cmd+Shift+S`, or click the
Export Frame button below the preview. The image is the first frame of a segment whose In is
at that position. It has the full display size of the video.

When a video file has two or more audio tracks, click the name of its clip on the timeline and
select a track in the **Audio Track** submenu. The export, the loudness measurement, the
waveform and the speech recognition use that track. On macOS the preview also plays that track
when the file allows it. When the preview of the file can play a different track, the submenu
shows a note. An FLV file has no such submenu.

A recording of a live stream can have a long gap, for example because the stream stopped for some
minutes. You can export a segment across the gap, and you can recognize the speech of such a video.
The export keeps the length of the gap. Where the audio is missing, it has silence. Where the video
is missing, it shows the last picture before the gap. Before QuipClip exports audio or recognizes
speech, it reads the audio to find the gaps. For a long recording on a slow disk, this can take some
minutes. During a long read, QuipClip shows its progress as a percentage.

The audio format can also change during a recording. For example, stereo can change to 5.1, or the
sample rate can change. The export and the speech recognition keep such audio in sync. For this,
QuipClip needs FFmpeg 7.1 or later.

QuipClip can recognize the speech of a video and make subtitles. The engine **Fun-ASR-Nano**
does this on your computer. It needs a model of less than 900 MB. Click **Download Model…** on the
Speech tab of Settings. The dialog shows the source, the size, the license and the folder before
the download starts. The model has its own license, the FunASR Model Open Source License
Agreement 1.1.

On Windows, Fun-ASR-Nano uses a discrete graphics card through Vulkan when the computer has one.
Otherwise, it uses the processor, and the recognition takes longer.

On macOS, you can also use a second engine, **macOS Speech Recognition**. It needs macOS 26 or
later. If the files of the language are not on the Mac, macOS downloads them first.

On macOS, you select the engine on the Speech tab. When you select no engine, QuipClip uses
Fun-ASR-Nano. If the engine to use is not available and the other one is, QuipClip uses the other
one. Before macOS 26, you can use only Fun-ASR-Nano, so download its model first.

To make subtitles:

1. Click the name of the video on the timeline.
2. Select **Recognize Speech…**.
3. Select the language of the speech.
4. Click **Recognize**.
5. Wait until the recognition finishes. To continue your work during the recognition, click **Run in
   Background**. The status bar then shows the progress.

To stop a recognition that runs in the background, click its progress in the status bar, and then
click **Cancel**. The recognition also stops when you open another project or clear the timeline.
QuipClip recognizes one file at a time. During a recognition, you cannot correct or delete the
subtitles of the audio track that QuipClip recognizes.

At the start of a recognition, QuipClip normally copies the audio of the video into a temporary file,
so that it reads the video only once. QuipClip normally also prepares the waveform from this copy.
When the recognition ends, QuipClip deletes the copy.

QuipClip recognizes the complete video, so you can mark the segments before or after this. The
preview then shows the subtitle of the frame on the picture. The export does not write the
subtitles into the video.

To see the subtitles in a list, click the Subtitles button below the preview. The subtitle window
lists the subtitles of the videos on the timeline, in the order of the timeline. You can move the
window to any place, also to a different display. To go to the time of a subtitle, right-click the
subtitle and select **Go to This Subtitle**, or double-click it.

You can also start a recognition from the subtitle window. Click **Recognize Speech…** there. When the
timeline has more than one video, then select the video in the menu. QuipClip opens the Recognize
Speech dialog in the main window. While the timeline has a video and no subtitle, the subtitle window
shows the progress of the recognition.

The list marks the subtitle at the playhead, and scrolls to it during playback. After you scroll to
a different part of the list, the list does not scroll automatically. To go back to the subtitle at
the playhead, click **Go to Current Time** at the top right of the subtitle window. The list then
scrolls automatically again. In a narrow window, this button shows only its icon.

An engine can recognize a word wrongly, so check the subtitles before you use them. To correct the
text of a subtitle, select the subtitle in the list and press `F2`. You can also right-click it and
select **Edit Text**. `Enter` saves the text, and `Shift+Enter` starts a new line. A click on a
different subtitle also saves the text. `Esc` closes the field and keeps the old text. If you close
the window while the field is open, QuipClip does not save the text. While the field is open, the
list does not scroll to the subtitle at the playhead.

To delete a subtitle, select it and press `Delete`, or right-click it and select **Delete**. If you
save an empty text, QuipClip also deletes the subtitle. **Undo** and **Redo** also apply to corrected
and deleted subtitles. You cannot change the times of a subtitle.

To save the subtitles as an SRT file, click **Export** in the subtitle window. You can also select
**File** > **Save Subtitles…**. After a recognition, you can also click **Save Subtitles…** in the
Recognize Speech dialog. The SRT file has one of these two contents:

- **Edited version**: only the subtitles in the marked segments, with the times of the exported
  video.
- **Original file**: all the subtitles of one video, with the times of that video.

**Export** can also save **Original file** as a JSON file. That file has the same subtitles and the
same times, for a script or for a later import.

Keep `.srt` or `.json` at the end of the file name. If you remove it, QuipClip adds it again, and can
then replace a file of that name without a question.

The times of **Edited version** are for an export of all segments, with the video and the audio,
and with the default preset. Another preset, an export of the audio only, or an export of some of the
segments can have other times. For audio files, the times are for an export of the audio. QuipClip
does not check the subtitles against a file that you exported. If you change the segments, the
export order or the default preset, save the subtitles again. When a segment starts or ends in the
middle of a subtitle, the file has the complete text of that subtitle, because QuipClip does not
know the time of each word. If less than 0.3 seconds of the subtitle are in the segment, the file
does not have that subtitle there.

To import subtitles, click **Import…** in the subtitle window. Then select an SRT file, or a JSON
file that QuipClip saved. When the timeline has more than one video, first select the video in the
menu. The file must be in UTF-8, or in UTF-16 with a byte order mark. Its times must be the times of
that video, as in **Original file**. When the video already has subtitles, QuipClip asks before it
replaces them.

QuipClip keeps the subtitles of the last successful recognition or import for each audio track of
each video. It does not keep them after you quit, open a project or restore an autosave. A project
file does not hold them. If a video on the timeline has subtitles with changes that you did not
export, QuipClip asks before it drops the changes. When you clear the timeline, QuipClip also removes
the subtitles, and **Undo** restores them.

To use the subtitles again later, export each video with **Original File (JSON)…**. After you open
the project, import each file. A file has only the subtitles of the audio track that the video uses
at that time. To keep the subtitles of another audio track, select that track, and export again with
a different file name. Before you import a file, select its audio track.

To save your work, press `Cmd+S`, or select **File** > **Save**. When the project has no file,
**Save** asks for a file name. **Save As…** asks for a file name each time. A project file has
the extension `.qcproj`. It holds the paths of the videos on the timeline, the segments with
their names and their export order, and the audio track that you chose for a video. It does not
hold the videos, so keep the video files. It holds only complete segments: an In point with no
Out point is not saved. **Save** replaces the project file, also when a second copy of QuipClip
saved the same file in the meantime.

The title bar shows the name of the project file, with a dot before the name when the project
has changes that are not saved. QuipClip asks you to save before you quit or open a project
when a project file has changes that are not saved. When the project has no file and the
timeline has segments, QuipClip tests whether an autosave holds the work. It asks you to save
only when this test fails. A quit also asks you to save when a trim of a segment edge gets no
result within 2 seconds.

QuipClip asks before you clear the timeline when the timeline has segments, or when a project
file has changes that are not saved. It cannot ask when the Dock of macOS, a logout, or the end
of a Windows session ends QuipClip. An autosave can keep the work then.

To open a project, press `Cmd+O` and select the project file, or drop the file on the window.
The project replaces the timeline. A project file opens alone. If you select or drop it with a
second project file, or with a video or audio file that has a supported extension, QuipClip opens
nothing. It ignores files with other extensions.

QuipClip looks for each video of the project at its saved path, and at the place that it had
relative to the project file. It checks each video against the facts that the project file
holds: the size, the modification time, and the timing of the video. If QuipClip does not find
a video, or the file changed, a dialog lists it. Click **Locate…** to select the file. When
QuipClip has each video, click **Open**. QuipClip does not open a project with a video file that
changed, because the segments could then show different frames. A video file whose size or
modification time changed counts as changed, also when its content is the same. An FLV file
that a recorder wrote further still opens, with the length that the project file holds.

If you remove all the videos from the timeline, the project closes. After that, **Save** asks
for a file name again.

QuipClip keeps the latest work of each project as an autosave in its data folder. It keeps
an autosave while the timeline has one or more segments, or while a project file has changes
that are not saved. QuipClip writes the autosave about 1 second after a change, so the last
edits before an exit can be absent from it. An autosave does not hold an In point with no Out
point, the selection, the subtitles, or the history of Undo.

**Autosaves to Keep** in the General tab of Settings sets the number of autosaves to keep: 5,
10, 20, 50, or 100. The default is 20. When there are more autosaves than this number, QuipClip
deletes older ones after each autosave. Some older autosaves can stay, such as one that
QuipClip cannot read, so there can be more autosaves than this number.

When you import videos into an empty timeline, QuipClip looks for autosaves that have one or
more segments. An autosave matches when it uses one or more of the imported videos at the same
path, and the video file still has the version that the autosave holds. An FLV file that a
recorder wrote further can match too, when its earlier part did not change. When QuipClip finds
a match, it asks whether to continue the earlier work. Select the work, and then click
**Continue**.

When the autosave is the saved state of its project file, and QuipClip can read that version of
the file, QuipClip opens the project file. Else QuipClip opens the work as a project with no
file. **Not Now** closes the prompt and keeps each autosave.

When you open a project file, QuipClip looks for autosaves with changes to this version of the
file that are not saved. It does not ask about the autosave of the current project, or about an
autosave that you chose to delete. When it finds one, it asks about the newest one. **Continue
Autosave** opens the work of the autosave with the project file, and the project then has
changes that are not saved. **Open Saved File** opens the project file and then deletes that
autosave.

To see the autosaves, select **File** > **Autosaves…**. The list does not show the autosave of
the current project. **Restore** opens the selected work as a project with no file. QuipClip
looks for each video at its saved path, and it checks each video as the open of a project does.
**Delete** asks first, and then deletes the selected autosave.

If the restored work had a project file, **Save** and **Save As…** propose its name and folder
until you save the project. The restored work can be older than that project file. To keep
both, save it under a different name. Restored work with no segment has no autosave, so save it
before you quit.

A quit keeps the autosaves. When you click **Don’t Save** for a project in a quit, QuipClip tries
to delete the autosave of that project before it exits. When you click **Don’t Save** before you
open another project, QuipClip deletes the autosave after the other project opens. When the open
stops, the work and its autosave stay. When two copies of QuipClip run at the same time, only
one of them keeps autosaves, usually the copy that started first, until it quits.

One export joins at most 256 parts and uses at most 83 source files. A segment that crosses
the end of a video on the timeline gives one part for each video.

Settings holds the `ffmpeg` path, the language, the theme, the timecode format, the number of
autosaves to keep, and the export presets. It also holds the model of the speech recognition. On
macOS, it also holds the engine of the speech recognition.

When a control has a key, its tooltip names the key. The table gives the main keys. `Cmd`
is the macOS key. On Windows, use `Ctrl`.

| Key                  | Action                                                                           |
| -------------------- | -------------------------------------------------------------------------------- |
| `Space`              | Play or pause                                                                    |
| `/`                  | Play the current segment, or the segment at the playhead. Stop at its last frame |
| `P`                  | Play the segments of the export in order. With `Shift`, play only the joins      |
| `←` `→`              | Paused: step one frame. Playing: jump 5 s. With `Shift`, 1 s. With `Cmd`, 30 s   |
| `,` `.` or `D` `F`   | Step one frame. With `Shift`, ten frames                                         |
| `↑` `↓`              | Go to the previous or the next edit point                                        |
| `Home` `End`         | Go to the start or the end                                                       |
| `I` `O`              | Mark In, Mark Out. `O` on the Out of the current segment finishes the segment    |
| `Shift+I` `Shift+O`  | Go to the In or the Out of the current segment                                   |
| `Esc`                | Finish the current segment. After an In, end a segment at the playhead           |
| `Delete` `Backspace` | Delete the selected segments                                                     |
| `Cmd+A`              | Select all segments                                                              |
| `F2`                 | Rename the selected segment                                                      |
| `Cmd+Shift+E`        | Change the export order                                                          |
| `Cmd+S`              | Save the project                                                                 |
| `Cmd+Shift+S`        | Save one frame as a PNG image                                                    |
| `Cmd+Z`              | Undo                                                                             |
| `Cmd+Shift+Z`        | Redo. On Windows, `Ctrl+Y` also redoes                                           |
| `=` `-`              | Zoom the timeline in or out                                                      |
| `\` or `Shift+Z`     | Zoom the timeline to fit                                                         |
| `Cmd+O` `Cmd+E`      | Open files or a project, export                                                  |
| `Cmd+,`              | Open Settings                                                                    |

## Connect an AI client

Use a local Model Context Protocol (MCP) client on the same computer
and under the same user account as QuipClip. The server starts off.

**Share a project.** Start with an empty timeline or open a project.
Click **AI** at the right end of the playback controls.
Choose the access you want, then enable the server.
Click **Copy connection prompt** and paste the prompt into
a client you trust. You can add a request such as “Find the first
mention of the interview date in the subtitles.”

| Access                  | What the client can do                                                                                                                               |
| ----------------------- | ---------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Read only** (default) | Read project information, existing subtitles and waveform levels.                                                                                    |
| **Assist editing**      | Read the project, view frames, listen to audio, transcribe speech, control playback, edit segments and open export settings. You start the export.   |
| **Full workflow**       | Do everything in **Assist editing**, browse local folders, open media and projects, and save projects and exports as new files without confirmation. |
| **Custom**              | Start with the current choices and adjust individual permissions.                                                                                    |

All connected clients get the same access until you stop the server.
Each new start defaults to **Read only**.

The prompt includes the path to QuipClip and a one-time pairing code.
On first use, it asks the client to get your permission to add the
`quipclip` entry to your personal MCP settings. Check the path before
you agree. Save only the bridge settings. Keep the code out of the
settings. If the client needs a restart and the code expires, copy
and paste a new prompt.

Each copy of the prompt creates a new pairing code for this editor and
cancels the previous code. The first local client to use the code
within two minutes gets the access you chose without a second confirmation.
The path and code can appear in chat history. Keep the prompt private. Your
client may send project data to its model provider.

**Manual setup with stdio.** If your client cannot add the entry,
expand **Manual setup** in **AI** and select **stdio**. Choose your
client and copy the configuration. Add the `quipclip` entry to your
personal MCP settings and keep the other entries. Reload the client
if necessary. You can do this before you enable the server.

The entry starts QuipClip with `--mcp-stdio` as a bridge. It contains
no port or secret. If you move the application, update the executable
path. To pair, enable the server and copy the connection prompt.

The client calls `connect` with the code and uses the returned
`connectionId` for each read or action. You can pair with several editors or
give another client a fresh code. Use `list_connections` to find the
connections of this bridge, `get_connection_status` to check one and
`disconnect` to end it. Chats that share a bridge can use the same
connections.

By default, clients can read the open project, including unsaved edits.
Try asking your client to list the segments in export order, find
a phrase in the subtitles or compare the audio levels around a cut.

| Tool              | What it returns                                                     |
| ----------------- | ------------------------------------------------------------------- |
| `get_status`      | The QuipClip version and available capabilities                     |
| `get_project`     | Clips, media information, segments, selection and playback position |
| `read_transcript` | Existing subtitles for a clip, optionally filtered by text          |
| `get_waveform`    | Peak and RMS levels from a waveform that is already available       |
| `get_frame`       | A JPEG picture at or after `atMs`                                   |
| `sample_frames`   | Up to six smaller JPEG pictures in the order given by `timesMs`     |
| `read_audio`      | Up to 15 seconds of mono WAV audio from the selected audio stream   |

After pairing, call `get_project` first. For reads of a clip, use the
returned `projectId` and `revision`. Use the `id` of the clip as
`clipId`. After an edit, call `get_project` again to get the new revision.

**Share pictures and sound.** The last three tools are off by default.
To share only pictures and sound in addition to project information,
go from **Read only** to **Custom** and select **Read pictures and audio**.
Check for `mediaRead` in `get_status`. QuipClip uses
external FFmpeg. For `read_audio`, use FFmpeg 7.1 or later. Your client
must support the returned images or audio.

These reads, like subtitles and waveforms, can cover the whole source,
including parts outside the marked segments. Times are in milliseconds
from the `startPts` of the media. For video, this is the first video
frame. To hear the first three seconds, use `read_audio` with `startMs`
set to 0 and `durationMs` set to 3000. These reads leave the playhead
in place and do not start transcription or waveform generation.

Near the end of a clip, there may be no frame at or after your time.
Try an earlier time.

A read near the end of a large FLV recording can time out while
QuipClip checks for changes after a reconnect. Leave the server on
and try the same read again. QuipClip can resume this check from
the last part it verified.

**Allow actions.** In **Custom**, you can let the client play a clip
without letting it read the pictures or edit the project.

| Permission            | Tools                                | What the client can do                                                                                    |
| --------------------- | ------------------------------------ | --------------------------------------------------------------------------------------------------------- |
| **Control playback**  | `control_playback`, `select_segment` | Play, pause, step, jump to a clip or time, or select one segment                                          |
| **Edit segments**     | `edit_segment`                       | Create, trim, rename, delete and reorder segments, or undo and redo its own edits                         |
| **Open export setup** | `open_export`                        | Open settings for all segments or the selected segments. You choose the destination and start the export. |

For each action, pass the current `projectId` and `revision`. A seek
uses `clipId` and `atMs` from the start of the source. A segment uses
exact source timestamps. Each of `start` and `end` has a `clipId` and
a `pts` value in that source's time base, written as a decimal string.
The segment includes its start and excludes its end.

Edits take effect immediately. The client can undo only the latest
step, and only if it belongs to the same connection. Direct HTTP
clients with the same token share that history. You can undo a
client's edits in QuipClip. If a call loses its reply, check the
project before trying again. The action may already have taken effect.

**Work from an empty timeline.** In **AI**, select **Full workflow**.
For narrower access, select **Custom** and allow just **Open files
and projects**, **Edit segments** and **Run exports**. Start the
server and pair the client. Give the client the full paths in your
request. For example, "Import `/Users/sam/Movies/interview.mp4`,
mark the first ten seconds and export that segment to
`/Users/sam/Desktop/intro.mp4`." On Windows, use paths such as
`D:\Footage\interview.mp4` and `C:\Exports\intro.mp4`.

| Permission                  | Tools                                        | What the client can do                                                                                                                                   |
| --------------------------- | -------------------------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Open files and projects** | `list_files`, `import_media`, `open_project` | List folders, media and projects, append a media file or open a `.qcproj` file. Project sources can be in different local folders.                       |
| **Save projects**           | `save_project`                               | Save the current project as a new `.qcproj` file. It can contain local source paths.                                                                     |
| **Recognize speech**        | `start_transcription`                        | Transcribe the entire source of a clip, including speech outside the marked segments, with an engine already set up on this computer.                    |
| **Run exports**             | `start_export`                               | Choose settings and write an export without asking you to confirm. The file can contain pictures and sound even if the client cannot read media samples. |

**File access applies across local folders** that QuipClip can access.
The client can send file paths to its AI provider. Give `list_files`
the absolute path of a folder in `directory`. It returns absolute
paths. For an import, open, save or export, give the absolute file
path in `path`. QuipClip refuses to discard unsaved work or choose a
replacement source. A save or export needs a new file in an existing
folder. QuipClip never overwrites an existing file through these tools.

**Run exports** lets the client call `list_export_presets`.
For `start_export`, use the active preset or specify a `presetId`.
Choose all segments or the current selection with `scope`. The client
can adjust streams, audio mode, gain, audio bitrate, frame size and
frame rate for this export. Use a file extension that matches the output.

Import, open, save, transcription and export return a `jobId`. Use
`get_job` to check progress and the result. Use `cancel_job` to stop
a transcription or export. Both calls take the current `projectId`
and the `jobId` from the same connection. Omit `revision` for these
two calls. After a job changes the project, call `get_project` again.
Started jobs can continue after a disconnect. Direct HTTP clients
with the same token share access to their jobs.

Each editor accepts up to eight paired connections. Closing the AI
window or letting a code expire leaves connections open. Disconnect
one paired client in **AI**, or stop the server to end all access.
If the bridge exits, pair again. If you switch projects manually,
turn the server off and on again and copy a new prompt. A successful
`open_project` shares the new project with all connected clients
and advances the project revision.

**Direct HTTP connection.** For a client that uses Streamable HTTP
and a bearer token, enable the server in **AI**. Expand **Manual setup**
and select **Direct HTTP**. Choose your client and copy the configuration.
Each editor has its own server name, port and token. Anyone on this
computer with the token can use the server. Keep this configuration out of shared
files and repositories. A restart changes the token and can change
the port. Regenerating the token keeps the port and disconnects paired
clients. In either case, replace the direct HTTP entry. The stdio
configuration stays the same.

## How it works

- The preview plays the file in the system web view. For FLV and MPEG-TS, and on macOS also
  for MKV and for most H.264 MP4 files whose picture size changes, `ffmpeg` copies the range
  that plays into fragmented MP4, and it does not decode the video. The web view then plays
  it through MediaSource. For an audio file, `ffmpeg` decodes the range that plays, and the
  web view plays the samples through Web Audio.
- Every edit point is a presentation timestamp from the source video stream, or from the
  audio stream of an audio file. So an edit point keeps the timing of a variable frame rate,
  and each source keeps its own timestamps.
- Segments use half-open `[inPts, outPts)` boundaries. The export cuts each part on the
  source PTS with `trim`. It gives the parts of different sources one frame size, frame
  rate, and audio format, and then joins them in segment order.
- The export compares the frame count of the output with the expected count. It reports a
  difference instead of writing a wrong cut.

## Build

Requirements: Node 26 or later, pnpm, Rust 1.90 or later, and CMake. See the
[Tauri prerequisites](https://v2.tauri.app/start/prerequisites/) for the platform
libraries. The speech library needs more tools:

- On macOS, CMake 3.16 or later, and Xcode or the Command Line Tools with the SDK of macOS 26 or
  later.
- On Windows, CMake 3.19 or later, and the [Vulkan SDK](https://vulkan.lunarg.com/sdk/home). The
  version of CMake must also support your version of Visual Studio. The installer of the SDK sets
  the variable `VULKAN_SDK`, which the build reads. Start a new terminal after the installation.

The first build compiles the speech library, which takes some minutes.

```bash
pnpm install
pnpm tauri dev      # run
pnpm tauri build    # package
```

See [Local checks](.agents/skills/dev-workflow/references/verification.md) for the
commands to run for each type of change.

## Documents

- [`docs/architecture.md`](docs/architecture.md) — the architecture, and the index of
  decision records.
- [`docs/releasing.md`](docs/releasing.md) — the steps of a release.
- [`.agents/decisions/`](.agents/decisions) — one record per decision.
- [`AGENTS.md`](AGENTS.md) — the rules an agent follows in this repository.

## License

MIT. See [LICENSE](LICENSE).
