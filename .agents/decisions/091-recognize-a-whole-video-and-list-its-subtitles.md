# 091. Recognize a whole video and list its subtitles

- Status: Accepted
- Date: 2026-12-21
- Deciders: capric98
- Amends: ADR 002, ADR 026, ADR 038, ADR 052, ADR 074, ADR 082, ADR 084, ADR 085
- Amended by: ADR 092, ADR 094, ADR 095, ADR 096, ADR 109, ADR 110, ADR 111

## Context

ADR 085 recognizes the speech of the marked segments, in the order of the export. The user must
mark the segments before the recognition, and an edit of a segment makes the result not current. A
user who wants to choose the segments from the text cannot do that, because the text comes after
the segments.

The user asked for these changes on 2026-12-21:

- A recognition reads the complete video. Its entry is in the menu of the video on the timeline.
- A subtitle button is next to Export Frame. It is enabled when QuipClip has recognized subtitles.
  It opens a window that moves freely and lists the subtitles in time order. A right click on a
  subtitle goes to its time.
- The duration readout of the marked segment moves to the left end of the transport bar. The bar
  then has room for the button, and the readout is on the side of the total in the timeline.

The user also chose between options:

- **Save Subtitles** offers both forms: the times of the edited video, and the times of the
  original video.
- The list is a native window of its own, not a panel in the main window.

ADR 085 rejected a recognition of each source from its start to its end, for two reasons: it
recognizes audio that no segment uses, and it does not give the times of the export. The user
accepts the first cost. "Save Subtitles" below removes the second reason.

## Decision

### Scope

This record changes the feature of ADR 085 on macOS. On Windows, the menu of a video, the File
menu and the transport bar have no item of this record, and its commands give `unsupportedTarget`.
The move of the duration readout applies to both platforms.

(Changed on 2026-12-22.) ADR 092 adds the feature on Windows. The rules of this record then apply
there too. The level of the subtitle window has another rule on Windows.

### The recognition of one video

The menu of a clip on the timeline has the item **Recognize Speech…**, after the items of the
audio. It opens the Recognize Speech dialog for the source of that clip. The item is disabled when
the source has no effective audio stream (ADR 070). The File menu of the title bar and the native
File menu lose their item Recognize Speech….

The request of a recognition has one source and one piece, and the segment count 1:

- The source has its path, its revision, and its override of the audio stream when it has one.
- The In PTS of the piece is the start PTS of the video. The Out PTS is the first of these that
  the probe gives and that is after the In PTS: `videoEndPts`, the start plus
  `videoDurationTicks`, or the start plus `approximateDurationSeconds`, rounded up to a tick. The
  duration of the web view is not used. The Out PTS is not an edit boundary, so ADR 002 permits
  the approximate value here. When the source has no start PTS or no such Out PTS, the dialog says
  that QuipClip cannot find the length of the video, and offers no Recognize. A video with no
  extent at all has no place on the ruler and so no menu (ADR 007), and it has no recognition.
- The preset is a fixed preset in the code: 48000 Hz, stereo, 30 frames per second, and no gain.
  The export presets do not change a recognition. The dialog no longer reads the settings
  document, a preset or a segment, so it loses the messages for them. The choice of the engine and
  the path of FFmpeg work as before.

The first and only piece starts at 0 in the audio of the recognition. A time of a cue is therefore
the time from the start PTS of the video. The command `start_speech_recognition` and the job of
ADR 085 do not change.

The graph of the export fills a gap in the audio only when the audio is more than 0.1 s behind its
timestamps (ADR 014, ADR 079). A cue after a shorter gap can therefore be up to 0.1 s early. The
error does not grow with the length of the video, because the graph corrects it when it passes
that limit. This record accepts it, in the preview, in the list and in both forms of the file.

A recognition can fail for the reasons of the preparation of an export. The user cannot remove a
part of the video from the request, so the messages of the dialog no longer name segments or a
preset. The message of `audioGapTooLong` says that the audio of the video has a gap of more than
60 seconds, or more than 60 seconds of silence that QuipClip must keep in memory, so it cannot
recognize this video. (Changed on 2026-12-23: a long gap no longer stops a recognition. The message
says that the audio has too many long gaps, ADR 096.)

The dialog shows the name of the video, the engine, the duration of the video and the language.
When the video has a result, the dialog says that a new recognition replaces it. The other rules
of the dialog of ADR 085 stay.

### The results

The main window keeps one result for each recognized audio, for the session. A result holds:

- Its key: the path and the revision of the file, and the effective audio stream.
- The engine and the language.
- The start PTS of the video and its video time base.
- The cues, with their times from the start PTS.

The result of a source is the result with the key that the source has now. So:

- An edit of the segments, a move of a clip and a change of a preset do not affect a result. The
  test for a current result of ADR 085 goes away.
- After a change of the audio track of a source, the source has the result of the new track, or
  none. After a change back, it has its first result again.
- Two clips of one source have the same result.

(Changed on 2026-12-23.) An import of a subtitle file also gives a result (ADR 094). That result has
no engine and no language.

A new recognition of the same key that works replaces its result. A recognition that fails or that
the user cancels keeps it. The open of a project, the Continue of an autosave entry and Clear
Timeline remove all results, as ADR 085 says. The removal of a clip keeps the result, so an Undo
finds it again. (Changed on 2026-12-23.) Undo of Clear Timeline brings the results back
(ADR 095).

### The subtitle on the preview

1. Find the result of the source of the frame on the screen.
2. Compute the time of the frame: its PTS less the start PTS, at the video time base.
3. Show the text of the cue that starts at or before that time and ends after it.

The rules of ADR 085 for a seek, for a stall and for the look of the text stay. The rule for the
piece of Play Program goes away, because the time does not depend on a piece. The playback state
therefore loses the piece that ADR 085 added to ADR 074.

### Save Subtitles

The item **Save Subtitles…** stays in the two File menus. The item of the title bar is enabled
when a source of a clip on the timeline has a result with a cue. The item opens a dialog of the
main window with two choices:

- **Edited video.** The cues inside the marked segments, with the times of the export. It is
  disabled, with the reason, when no segment is marked, or when steps 1 to 3 of "The times of the
  edited video" leave no cue. It is also disabled while the page reads the settings, after a
  failed read that leaves the page with no settings, and when the settings give no preset. The
  open of the dialog reads the settings when the page has none, as the Recognize Speech dialog
  did.
- **Original video.** All cues of one video, with the times of that video. The videos of this
  choice are the sources of the clips on the timeline that have a result with a cue, each one
  once, in the order of their first clips. With more than one, the dialog has a list of them, and
  selects the first.

(Changed on 2026-12-28, ADR 109.) The labels of the two choices are "Edited version" and "Original
file", because a source can be an audio file. This record and the code keep the older names.

Until the user selects a choice, the dialog selects Edited video when it is enabled, and Original
video otherwise. So the end of the read of the settings can change the selection. When the choice
of the user becomes disabled, the dialog selects by the same rule again. (Changed on 2026-12-29:
a change of the results does not change a selection that stays enabled, ADR 110.) The button Save
Subtitles… at the end of a recognition closes that dialog and opens this one, with the recognized
video selected in the list. **Save** opens the save dialog of the system through `save_subtitles`,
which does not change. After a save, the dialog closes. After a failure, the dialog stays open and
shows the error, so the separate error dialog of ADR 085 goes away.

**The times of the edited video.** The new command `export_piece_starts` takes the sources, the
pieces, the segment count and the preset of the whole export, as the request of ADR 085 had them.
It makes the plan with the checks and the probes of a recognition, and leaves out the steps that
do not change a start: the read of the gaps in the audio, the graph file and the run of FFmpeg. So
a gap inside the audio does not fail it. It returns the start of each piece by the rule "The start
of each piece" of ADR 085. The times are those of an export with video and audio, also when the
preset starts with one stream only. (Changed on 2026-12-27: for audio sources, they are those of an
export with only audio, ADR 109.) The page then makes the cues:

1. For each piece in the order of the export, take the result of its source, and each cue that
   overlaps the piece. The In and the Out of the piece count from the start PTS of the video. Cut
   the cue to the piece.
2. When a piece starts on the same source at the PTS at which the piece before it ends, the parts
   of one cue on the two sides of that join are one part. It keeps its first and its last piece.
3. Remove a part that a cut made shorter than 300 ms, in the time of the source. Such a rest is
   most often the end of the sentence before the segment. A cue that no cut changed always stays.
4. Move the start of the part with the start of its first piece, and the end of the part with the
   start of its last piece: the start of the piece, plus the time in the source less the In of the
   piece. Round each time to whole milliseconds (ADR 002). The starts of the pieces are numbers of
   seconds, as `finished` gives them, so the arithmetic is on doubles. A time that lies in the
   middle between two milliseconds can round to either of them.
5. Apply rule 6 of "The cues" of ADR 085 to the list: a cue that ends after the start of the next
   cue ends at that start, a cue ends at least 1 ms after its start, and the next cue moves to
   that end when it must.

ADR 085 says that only the preview uses the starts of the pieces. This file uses them now, and the
preview does not. Their error is the bound of ADR 085. For a piece of 2 output frames or more,
that is at most the part of its audio that is longer than its video, plus one sample and 2.25 µs.
It is reached only when a chain loses samples, which ADR 085 measured only in chains of 3 ms or
less. This record accepts the error.

An edit of the segments therefore needs no new recognition. A source with no result gives no cue,
and the dialog says how many videos of the segments have no subtitles. The user can close the
dialog while the command runs. The page then ignores its answer and opens no save dialog.

**The times of the original video.** A player counts from the start of the container, and a cue
counts from the first video frame. So the page adds one offset to the two times of each cue: the
video start less `formatStartTime` of the probe, when the probe gives that value and the
difference is more than 0. The page computes the difference as an exact rational and rounds it
once to whole milliseconds (ADR 002).

**Limits.** `save_subtitles` takes at most 100,000 cues. A save of more cues fails with the
message of `invalidRequest`.

**The names.** Edited video suggests the name that ADR 085 gives. Original video suggests the name
of the file of the video, with `.srt`.

### The subtitle button

The transport bar has a Subtitles button directly after Export Frame, on macOS only. (Changed on
2026-12-22.) Windows has the button too (ADR 092). It is enabled
when a source of a clip on the timeline has a result with a cue. When it is disabled, its tooltip
says that the user can recognize the speech from the menu of a video. A click opens the subtitle
window, or brings the open one forward. The button has no key. (Changed on 2026-12-23.) By ADR 094,
the button is always enabled, because the window can import subtitles.

### The subtitle window

The subtitle window is a third native window, with the label `subtitles`. It follows the rules of
the Settings window in ADR 038: at most one, the title bar of the system, no parent, one chunk
with a root of its own, hidden until its first render with the fallback of 5 seconds, and tests
that pin its commands and its permissions. These rules differ:

- It opens at the right side of the main window, 400 by 640, at least 280 by 240, and inside the
  work area of the monitor. On a monitor with a lower work area, it opens with less height.
- It stays above the other windows of QuipClip while a window of QuipClip has the focus. A click
  in the main window would otherwise hide the list behind it. When no window of QuipClip has the
  focus, it is a normal window, so it does not cover other applications. Rust sets the level from
  the focus of all the windows of QuipClip, after each change of a focus and after each show and
  each end of a window. (Changed on 2026-12-22.) On Windows, the main window owns the subtitle
  window, and Rust sets no level (ADR 092).
- It can show on the full screen space of the main window (`fullScreenAuxiliary` of AppKit), and
  it has no full screen mode of its own.
- A close request closes it at once, because it holds nothing that the user can lose. (Changed on
  2026-12-23.) A text that the user edits at that moment goes away with it (ADR 095).
- Rust destroys it when the main window is destroyed, and when the page of the main window loads
  again.

(Changed on 2026-12-29.) By ADR 111, a window with a clip and no subtitle shows the recognition that runs.
With no such recognition, it offers one, or it names only the import when no file on the timeline has audio.
With no clip on the timeline, it still asks for a file. The message of the current row also has that
recognition.

(Changed on 2026-12-23.) ADR 094 adds a bar above the list, with an import and an export of the
subtitles. The page then asks the main window through three commands of that record.

**The list.** The window shows the clips that have a result with a cue, in the order of the
timeline. Each row has the time on the timeline to which its jump goes, in the timecode format of
the ruler, and the text. With more than one clip on the timeline, the name of the video is above its
rows. With no row, the window says that there are no subtitles. The window draws only the rows near
the visible part, because a long video gives thousands of rows. The list holds the first 100,000
rows. When there are more, a line at its end says that the list is not complete. A text of more than
1,000 characters is cut in the list. The web view limits the height of an element to about 33.5
million pixels. A list of 100,000 rows passes that limit only when a row has more than 15 lines on
average, and its last rows are then out of reach. This record accepts that limit.

**The current subtitle.** (Added on 2026-12-21.) The user asked for a list that marks the subtitle
of the preview and follows the playback.

The current subtitle is the last cue of the attached clip that starts at or before the frame on the
preview. The preview shows a cue only until its end, but the list keeps the mark until the next cue
starts. So the mark does not go away in each short pause, and it gives the place of the playhead in
a long one. There is no current subtitle in these cases:

- The frame is before the first cue of the clip.
- The source of the clip has no result with a cue.
- The preview knows no frame, by the rules of the subtitle on the preview (ADR 085). While a seek is
  pending, the mark stays, as that subtitle does.
- The list was cut before that row.

The row of the current subtitle has a bar at its left edge and a text colour of its own, and
`aria-current` states it. The mark is not the selection: a row can have one of them, both, or none.
A selected row keeps the text colour of the selection, because the colour of the mark has too little
contrast on that fill, and the bar alone marks it. The mark never changes the height of a row.

**The list follows the current subtitle.** When the current subtitle changes to a row that is not
completely in view, the list scrolls so that the row starts at a quarter of the height of the
window. When the row is completely in view, the list does not move. So the text stands still while
the user reads it, and it moves on by most of a window at a time. A new list with the same cue and a
new size of the window do not change the current subtitle, so the list does not scroll to it then.

- **The end of the following.** After each movement of a scroll of the user, at the end of that
  scroll, and after each key that moves the selection, the list follows only when a part of the
  current row is in view. A user who scrolls to another place can therefore read there. A scroll
  while there is no current subtitle also ends the following.
- **The start again.** The list follows again when a scroll brings a part of the current row into
  view, when the current subtitle moves to a row that is completely in view, and when the user
  clicks **Go to Current Time**. That button is at the right end of the bar (ADR 094). It is enabled
  while there is a current subtitle, the list does not follow it, and no field is open (ADR 095). It
  scrolls to the row, and does not move the playhead. (Changed on 2026-12-30.) Before, the button had
  the name Show Current Subtitle. It was over the lower edge of the list, and it was there only while
  the list did not follow. The user found it confusing, and it covered rows during the playback. A
  new size of the window can put the current row out of view while the list follows. The button is
  disabled then, until the user scrolls.
- **The wait.** The list does not scroll by itself while the menu of a row is open, while the user
  scrolls, and for one second after the last move or press of the pointer in the list. Another row
  could otherwise come under the pointer before a click. When the wait ends, the list scrolls to the
  row that is current then. A scroll of the user during the wait cancels that scroll, and so does a
  key that moves the selection. (Changed on 2026-12-23.) The list also does not scroll by itself
  while the user edits the text of a row (ADR 095).
- **The measured heights.** The list measures a row when the row is in the document. Until then, the
  row has an estimate. While the list follows, it decides whether a new current row is in view only
  after it measured the rows there. While it does not follow, a row that becomes current before that
  measurement does not start the following. After a key, an estimate can decide.
- **A new window** follows from its start.

The main window decides which row is current, because it has the frame and the results. It sends the
number of the row with the revision of its last list, after each open, after each new list and after
each change of the row. It sends one message at a time, and only the newest state goes after it.
Rust keeps the last message beside the list, and the page of the subtitle window reads it, as it
reads the list. The page shows the mark only when the two revisions are equal. A message for a newer
list waits for that list. When a new list comes before its message, the mark stays on the same cue,
as the selection does.

**A jump.** A right click on a row selects it and opens a menu with the item **Go to This
Subtitle**. A double click and Enter do the same action with no menu. The arrow keys Up and Down,
Home and End move the selection. When a new list comes, the selection stays on the same cue: the
same clip, and the same start and end in the video. It goes away when the new list does not have
that cue. A new list closes an open menu. (Changed on 2026-12-23.) The menu also has the items
**Edit Text** and **Delete**, with the keys `F2`, `Delete` and `Backspace`. The list that comes with an
edit of the user keeps the menu open while it has the subtitle of the menu (ADR 095).

The main window computes the target on the grid of the clip of the row, not on the sequence,
because clips with different frame rates have no common grid:

- With an exact frame grid (ADR 022), the target is the first frame whose nominal start is at
  least 2 ms after the start of the cue, so the preview shows that subtitle. The 2 ms are for a
  recording whose frames start up to 1.33 ms before their nominal start (ADR 022). A cue that
  starts at 0 has the first frame as its target. When that frame starts at or after the end of the
  cue, or is after the last frame of the clip, the target is the first frame whose nominal start
  is at or after the start of the cue. When that frame does not fit either, the target is the
  frame that holds the start.
- Otherwise the target is the time of the start of the cue on that clip.

When the clip must be attached first, the navigation that waits keeps the time of the cue. When
the element of the clip is ready, the playback chooses the frame, the PTS or the approximate clock,
by the rules of a time jump (`timeJump.ts`). While the calibration is still open, the playback
store defers that seek, as it defers each other seek (ADR 022). When the jump must also play
after a change of the clip, the navigation waits for the calibration before that choice (ADR 052).

The seek goes to the clip by its id, also when another clip is attached. `seekToClipFrame` of the
playback takes the option `keepPlaying`, and a seek to a time of a clip gets the same form. A
video that plays keeps playing, as for a time jump (ADR 052). The limit of ADR 052 holds here too:
a jump onto an element that is ready but still calibrates ends paused. A jump ends Play Program
and Play Joins, and the playback then stays paused at the target, as ADR 074 says for a seek of
the user.

**The keys of the main window.** While the subtitle window has the focus, its page takes the keys
of the list itself. It matches each other key press against the key table (ADR 026), and sends
these actions to the main window:

- `togglePlayback`, `markIn`, `markOut`, `undo` and `redo`.
- `stepOrJumpBack`, `stepOrJumpForward`, `stepBackOneFrame`, `stepForwardOneFrame`,
  `stepBackTenFrames` and `stepForwardTenFrames`.
- `jumpBackOneSecond`, `jumpForwardOneSecond`, `jumpBackThirtySeconds` and
  `jumpForwardThirtySeconds`.

The message holds the action and whether the key press repeats a held key. The page applies the
repeat rule of the key table before it sends. The main window then does what its key layer does for
that action: it applies the rule of ADR 074 for a program play (`takeOverProgramPlay`), and then
plans and runs the action when that rule leaves something to do. `jump_to_subtitle` and
`run_subtitles_shortcut` are synchronous commands, so the main window gets the actions in the order
of the key presses and the clicks. The arrow keys Up and Down, Home and End, and Enter belong to the
list. While the button Go to Current Time has the focus, Enter and Space belong to the button.
The window has no other key of its own. The key equivalents of the macOS menu, such as `Cmd+O` and
`Cmd+W`, keep their action, as in the Settings window.

**The messages.** The main window is the only owner of the results. It makes the list, with a
revision. A revision is a number of microseconds since the Unix epoch, and each one is higher than
the one before it, as the `sequence` of the other jobs of the main page. Rust keeps the newest
list for the page of the subtitle window:

| Command                    | Window    | Use                                                           |
| -------------------------- | --------- | ------------------------------------------------------------- |
| `open_subtitles_window`    | main      | Stores the list, and opens the window or brings it forward    |
| `update_subtitles_window`  | main      | Stores a new list. It returns false when no window is open    |
| `set_current_subtitle`     | main      | Stores the current row. It returns false as the update does   |
| `export_piece_starts`      | main      | Gives the starts of the pieces for the edited video           |
| `read_subtitle_list`       | subtitles | Returns the stored list                                       |
| `read_current_subtitle`    | subtitles | Returns the stored current row, with the revision of its list |
| `jump_to_subtitle`         | subtitles | Sends the revision and the number of a row to the main window |
| `run_subtitles_shortcut`   | subtitles | Sends one action and its repeat flag to the main window       |
| `close_subtitles_window`   | subtitles | Closes the window that calls it                               |

Rust sends `subtitles-window:list-changed` to an open subtitle window after each new list, also when
an open brings that window forward. A new window gets no event, because its page reads the list when
it opens. Rust sends `subtitles-window:current-changed` to an open subtitle window after each new
current row. Rust sends `subtitles-window:jump` and `subtitles-window:shortcut` to the main window.
The subtitle window has no permission to send an event. Rust checks the input of each command: at
most 100,000 rows, at most 1,000 characters in a text, and only the named actions.

These rules keep the order:

- The main window sends no update while `open_subtitles_window` runs. When the command returns, it
  sends one update if the list changed in that time. A build that fails clears the stored list.
  (Changed on 2026-12-29.) By ADR 111, the main window waits for 15 seconds at most. It then sends an
  update also while the command runs, and a new list when the command answers later that it worked.
- Rust stores a list only when its revision is higher than the revision of the stored list. The
  page of the subtitle window listens before its first read, and ignores a list that is not newer
  than the list that it shows.
- After an update that returns false, the main window sends no more lists until the next open. It
  ignores that answer when a newer open started after the update.
- When an update or the message of a current row fails, the main window sends the newest state again
  after the next change of the list or of the current subtitle. (Added on 2026-12-21.) (Changed on
  2026-12-29.) By ADR 111, a timer sends the newest state again after a failure. A change of the current
  subtitle sends a failed current row at once, but not a failed list. The page also looks for a new value
  with no event.
- When the page of the main window loads again, Rust takes the time of the load as the floor,
  clears the list and destroys the window. It refuses each open and each update with a revision
  below the floor, as the other jobs do for a late request of the old page. An open also compares
  its revision with the floor after the build and before the fallback reveal, and destroys its
  window when the revision is below it. The end of the main window refuses each later open.

The main window makes a new list when the window is open and one of these changes: the clips, the
place of a clip on the timeline, the result that a source of a clip has, the timecode format, or
the name of a video. A change of the audio track of a source changes the result that it has.

The main window accepts a jump only when its revision is the revision of its last list. It ignores
a jump and an action while a dialog, a menu or a file dialog is open in it, as it does for the
native menu (ADR 026).

The subtitle window follows the theme and the language through `preferences:changed`.

### The duration readout

The duration readout of the segment moves from the right end of the transport bar to the left end
of its left column, and its text aligns to the left. ADR 084 keeps Play in the middle, and the
readout still moves no control.

A measurement by the method of ADR 084, in a page 1235 pixels wide, gave these widths. Each outer
column has 571.5 pixels there:

| Column | Content                                                     | English | Chinese |
| ------ | ----------------------------------------------------------- | ------- | ------- |
| Left   | the controls                                                | 430.8   | 444.0   |
| Left   | the controls, a gap of 16, and the readout of segment 2000  | 568.0   | 553.6   |
| Right  | the controls                                                | 434     | 434     |
| Right  | the controls, a gap of 16, and one more button of 40        | 490     | 490     |

The narrowest bar that holds each readout up to segment 9999 is now 1228 pixels wide, and 1243 for
a number of five digits. The minimum width stays 1235. That leaves 3.5 pixels in the left column
for a web view that draws the text a little wider. The size at start does not change, because unit
75 is 1226 pixels wide.

### Changes to other records

- ADR 002: an approximate duration can also be the end of the range that a recognition reads. It
  still decides no edit boundary.
- ADR 026: the native File menu loses Recognize Speech. The key table loses the action
  `recognizeSpeech`.
- ADR 038: a third window exists. The main window gets `open_subtitles_window`,
  `update_subtitles_window`, `set_current_subtitle` and `export_piece_starts`. The subtitle window
  gets the other five commands of the table and the permissions to listen, to show itself, to set
  its focus, its title and its theme.
- ADR 052: a navigation to a clip by its id takes `keepPlaying`, for a frame and for a time.
- ADR 074: the playback state no longer gives the piece of the part that plays.
- ADR 082 and ADR 084: the readout is in the left column.
- ADR 085: this record replaces "The audio of a recognition" for the request of the page, "The
  result", "The subtitle on the preview" and "Save Subtitles…" where they differ, and the entry in
  the File menu. The engines, the model, the workers, the processes, the cues and the commands of
  a recognition stay.

### Out of scope

- A recognition of several videos with one action.
- An edit, a search or a copy of the subtitles in the list. (Changed on 2026-12-23.) By ADR 095,
  the user can edit the text of a subtitle and delete a subtitle.
- The place of the subtitle window after a restart.
- The results in the project file or in an autosave entry.

## Rejected alternatives

- **The starts of the pieces from the durations in the page.** The export rounds each piece to
  whole frames and samples, so the error grows with each join. Rust has the exact rule, and a copy
  of it in the page would be a second rule.
- **A recognition of the segments beside the recognition of the video.** Two kinds of result need
  two rules for the preview, for the list and for the save. The cues of the video give both forms.
- **A floating panel in the main window.** It covers the preview or the timeline, and it cannot
  move to another display. The user chose a native window.
- **A child window of the main window.** On macOS it moves with its parent, so the user cannot
  place it freely.
- **A window that is above all applications.** It would cover other applications after the user
  leaves QuipClip.
- **A list that keeps the current subtitle in the middle.** The text then moves with each cue, so it
  is hard to read, and a click more often meets another row.
- **A list that always follows.** The user could not read another part of the list during the
  playback.
- **A jump on the right click itself, with no menu.** A right click opens a menu everywhere else
  in QuipClip and in macOS, and a jump with no menu is easy to do by mistake.

## Consequences

- The user can recognize a video first, and then choose the segments from the text.
- A recognition of a long video takes longer than a recognition of short segments of it. In the
  test of ADR 085, 48 minutes of audio took 53 seconds with Fun-ASR-Nano.
- A project with several videos needs one recognition for each video.
- A cue that a segment cuts keeps its whole text, because QuipClip does not know the time of each
  word. The text can then hold words that the segment does not have. A part of a cut cue that is
  shorter than 0.3 seconds goes away. (Added on 2026-12-21.) ADR 085, "The times inside a segment
  of Fun-ASR-Nano", gives the conditions for token or word times from that engine.
- Audio before the first video frame gives no cue. Audio after the last frame gives none when the
  probe reads the exact end of the video.
- QuipClip refuses a video when it finds a gap of more than 60 seconds inside its audio. The
  export has the same limit for one segment (ADR 014), but there the user can mark two segments
  around the gap. When the read of the gaps fails or takes too long, QuipClip does not refuse the
  video, as in ADR 014. (Changed on 2026-12-23: QuipClip cuts the audio at its long gaps, so it
  recognizes such a video. It refuses a video only when the silence that the plan counts is still more
  than 60 s after the cuts that ADR 096 permits.)
- The Edited video form has the times of an export with the preset that the setup step would use,
  as ADR 085 says for its file.
- With no exact frame grid, or in a recording whose frames lie far from their nominal starts, a
  jump can show the frame before the start of the cue. The subtitle then shows when the video
  plays.
- The built application must confirm: the place of the subtitle window on a second display, its
  level above the main window, its place above a main window in full screen, and the keys in it.
