# 094. Import and export subtitles in the subtitle window

- Status: Accepted
- Date: 2026-12-23
- Deciders: capric98
- Amends: ADR 038, ADR 085, ADR 091
- Amended by: ADR 095, ADR 109, ADR 111

## Context

ADR 091 keeps the result of each recognition in the main window, for the session. A quit, the open
of a project, the Continue of an autosave entry and Clear Timeline remove the results. The user then
recognizes the speech again. **Save Subtitles…** writes a SubRip file, but QuipClip cannot read one.

On 2026-12-23 the user asked for an export of the subtitles as SubRip or JSON, and for an import.
The user proposed to keep the Subtitles button enabled, and to put the import and the export in the
subtitle window.

The main window is the only owner of the results (ADR 091). The subtitle window shows a list that the
main window makes. It can send a jump or an action, and it gets no answer. An import and an export
need an answer, because the user must see a failure in the window of the click.

## Decision

### The Subtitles button

The button of the transport bar is always enabled, on macOS and on Windows. When there is no
subtitle, the window opens and says how to get subtitles.

### The bar of the subtitle window

The subtitle window has a bar above the list, with the buttons **Import…** and **Export**:

- **Import…** is enabled while the timeline has a video. With one video, a click starts the import
  for that video. With more videos, the button opens a menu with their names, and the import starts
  for the video that the user selects.
- **Export** is enabled while a video on the timeline has a subtitle. It opens a menu. The first item
  is **Edited Video (SRT)…**. Each video that has a subtitle has the items **Original Video (SRT)…**
  and **Original Video (JSON)…**. With more than one video on the timeline, the name of the video is
  above its two items.

While an import or an export runs, the two buttons are disabled. The list and its keys work as
before.

(Changed on 2026-12-29.) ADR 111 adds the button **Recognize Speech…** before these two, the request
`recognize` to `ask_main_window`, and the field `canRecognize` to `videos`.

(Changed on 2026-12-30.) The button **Go to Current Time** of ADR 091 is at the right end of the bar. It
only scrolls the list, so an import or an export does not disable it.

A notice between the bar and the list says how an import or an export ended. It gives the number of
the imported subtitles, or the name of the file that QuipClip wrote, or the failure with its
diagnostic (ADR 011). A cancel shows no notice. The notice goes away when the user closes it, and
when the next import or export starts.

To know the videos, the list of ADR 091 gets the field `videos`. It holds each video of the timeline
once, in the order of the first clips, also when the video has no subtitle: the source id, the name
that the Save Subtitles dialog shows, and whether the video has a subtitle. The main window also
sends a new list when only these values change.

While a menu of the bar or a dialog of the window is open, the page takes no key for the list and
sends no action to the main window. The keys of the system and of the macOS menu keep their action
(ADR 091, ADR 092). While a button has the focus, Enter and Space belong to the button, as for Go to
Current Time.

### The import

1. The command `open_subtitle_file` opens the open dialog of the system on the subtitle window, for
   `.srt` and `.json` files. It reads the file that the user selects, by the rules of "The files".
   It returns the name of the file and the cues.
2. The window asks the main window to import the cues for the video.
3. When the video has a subtitle at that time, the main window changes nothing. It answers with the
   number of its subtitles and with a number that names the stored result. The window then asks the
   user whether to replace them. **Replace** sends the request again with the number of that result.
   **Cancel** ends the import. The main window replaces only the result with that number. When the
   video has another result by then, step 3 starts again with that result. (Changed on
   2026-12-23.) The question also says when the subtitles have changes that no file has (ADR 095),
   and **Replace** sends that fact back. When the question named no such changes and the subtitles
   have some by then, step 3 also starts again.
4. The main window stores the cues as the result of the source (ADR 091, "The results"). The result
   has no engine and no language.

The result belongs to the audio stream that the source has when the main window gets the request. So
the subtitles show at once, also when the user changed the audio track while the open dialog was
open. The preview, the list, Save Subtitles, the export and a new recognition use this result as they
use the result of a recognition. The rules of ADR 091 that remove a result stay.

A time in the file counts from the start of the container, as in the Original video form of ADR 091.
The main window subtracts the offset of that form from each time. A cue that starts before the first
video frame then starts at that frame. A cue that ends at or before that frame is left out, and the
notice gives the number of such cues.

The main window refuses the import in these cases, with a reason for each one, and the result of the
source stays:

- No clip on the timeline has the source.
- A recognition of the same audio runs. Its end would replace the imported subtitles.
- The probe of the source gives no start PTS.
- No cue is left.

### The export

1. The window asks the main window for the cues of the form.
2. The main window makes the cues as Save Subtitles makes them (ADR 091). For Edited video, it first
   reads the settings when the page has none, and waits for the end of that read. Then it takes all
   facts of the export from the stores at one time. The answer holds the cues and the suggested name.
   For Original video, it also holds the three facts of the JSON file. For Edited video, it also holds
   the number of the videos of the marked segments that have no subtitles, and the notice shows that
   number.
3. The command `save_subtitles` opens the save dialog of the system on the subtitle window, and
   writes the file. A change of the subtitles or of the segments after step 2 does not change it.

(Changed on 2026-12-28, ADR 109.) The labels of the two forms are "Edited version" and "Original
file".

When the main window cannot make the cues, it answers with the reason. For Edited video, that is the
reason that the Save Subtitles dialog shows, or the failure of `export_piece_starts`. For Original
video, the video is no longer on the timeline, or it has no subtitle now. The main window never takes
another video instead.

One `save_subtitles` runs at a time in the application, from the open of its dialog to the end of the
write. A second call from the other window gives the new code `busy`.

The dialog **Save Subtitles…** of the main window stays, and it writes SubRip only. The JSON form is
for an import, so it is in the window that has the import.

### The files

**The JSON file.** It has the times of the Original video form, in whole milliseconds:

```json
{
  "format": "quipclip-subtitles",
  "version": 1,
  "video": "recording.flv",
  "engine": "funAsrNano",
  "language": "zh",
  "cues": [{ "startMs": 1200, "endMs": 3400, "text": "…" }]
}
```

`video` is the name of the file of the video. `engine` and `language` are not there when the result
has none. These three fields are for people and scripts, and an import does not use them. An import
ignores each field that it does not know, and it refuses a version above 1 with `newerVersion`.
`save_subtitles` writes the file as it writes SubRip (ADR 085): UTF-8 with no byte order mark, with
`fsutil`, and with `.json` added to a name that does not end with it.

**A read of a file.** The extension `.json`, in any letter case, selects JSON. Each other file is
SubRip. The text is UTF-8, or UTF-16 with a byte order mark. The command refuses another encoding
with `notText`, and a file of more than 64 MiB with `fileTooLarge`.

**A read of SubRip:**

1. A line ends at CRLF, LF or CR.
2. A time line is `HH:MM:SS,mmm --> HH:MM:SS,mmm`. The hours have one digit or more, a full stop can
   take the place of the comma, and the spaces around the arrow are optional. What follows the second
   time after a space, such as a position, is ignored.
3. The text of a cue is each line after its time line, up to the next time line. A line that is
   directly before a time line and that has only digits is the number of a cue, and not text. White
   space at the two ends of that line does not count.
4. The tags `b`, `i`, `u`, `s` and `font` go, in any letter case, and each part `{\…}` goes. QuipClip
   shows plain text only.

**The cues of the two formats.** These rules give a list that each other part of QuipClip accepts:

1. In a text, each tab becomes a space, and each other control character that is not a line feed
   goes. The white space at the two ends of each line goes, and then each empty line goes.
2. A cue with no text is left out.
3. The cues go in the order of their starts. Cues with the same start keep the order of the file.
4. All cues with the same start and the same end become one cue at the place of the first of them,
   also when another cue is between them. Each text is on lines of its own, in the order of the file.
   Some files hold two languages in this form.
5. The rule for the times in rule 6 of "The cues" of ADR 085 applies. A cue that ends after the start
   of the next cue ends at that start. A cue ends at least 1 ms after its start, and the next cue
   moves to that end when it must. A cue with only punctuation stays, because the file has it.
6. The limits of `save_subtitles` apply to the list: 100,000 cues, 1,000 characters in a text, and
   the largest time. A file that passes a limit gives `invalidFile`, with the limit as its detail.

A file with no cue gives `noSubtitles`. A JSON file with another shape gives `invalidFile`, with the
fault as its detail. A read that fails gives `readFailed`. The other codes are those of
`save_subtitles`: `unsupportedTarget`, `canceled` and `commandExecutionFailed`.

An export of the Original video form and an import for the same video give the same cues, when the
file is not larger than 64 MiB. SubRip has two exceptions: a line of the text that looks like a time
line, and a part that rule 4 of SubRip removes. JSON has none. With at
most 100,000 cues, a file is larger than 64 MiB only when its cues have more than 600 bytes on
average.

### The requests to the main window

The page of the subtitle window has no permission to send an event (ADR 091). It asks through Rust:

| Command                    | Window    | Use                                                             |
| -------------------------- | --------- | --------------------------------------------------------------- |
| `ask_main_window`          | subtitles | Sends one request, and returns the answer of the main window     |
| `take_subtitles_request`   | main      | Returns the request with a number, or null                      |
| `answer_subtitles_request` | main      | Gives the answer. It returns false when no request waits for it  |
| `open_subtitle_file`       | subtitles | Opens the open dialog, and returns the cues of the file          |
| `save_subtitles`           | both      | Opens the save dialog on the window that calls it (ADR 085)      |

(Changed on 2026-12-23.) ADR 095 adds the requests `edit` and `exported` to `ask_main_window`, and a
number to the answer to an export.

1. `ask_main_window` keeps the request under a new number, sends `subtitles-window:request` with that
   number to the main window, and waits. An import can hold 100,000 cues, so the event holds only the
   number.
2. The main window takes the request, does its work, and answers. It answers each request that it
   takes, also when its work fails. When the call of the answer fails, it answers one more time. For
   an import that is the same answer, because the import can be complete. For an export, whose answer
   can be large, it is a short failure.
3. `ask_main_window` returns the answer.

These rules hold:

- Rust does not read a request or an answer. It accepts a JSON object, and the page that gets it
  checks its shape.
- Two requests have no order. A page that needs an order waits for the answer before it asks again.
- The main window also answers while a dialog, a menu or a file dialog is open in it. A jump and an
  action do nothing then (ADR 091). But an export only reads, and an import comes after the user
  selected a file, so QuipClip must not ignore it.
- A request that the main window does not take in 10 seconds goes away, and `ask_main_window` fails
  with `noAnswer`. A later take gives null, so a request that failed in this way changes nothing.
- A request that the main window took has no time limit, because an export can wait for FFmpeg. Until
  the answer, a second take gives the same request again. Tauri can repeat a call when it cannot read
  the response.
- When the page of the main window loads again, each request that waits fails with `superseded`. When
  the main window ends, each one fails with `closed`, and so does each later call.
- The end of the subtitle window does not stop a request. The main window does the work, and nobody
  reads the answer. An import that needs no question is then complete. An import that needs a question
  changes nothing. The answer or the limit of 10 seconds removes the request.

### Changes to other records

- ADR 038: the subtitle window gets `ask_main_window`, `open_subtitle_file` and `save_subtitles`. The
  main window gets `take_subtitles_request` and `answer_subtitles_request`.
- ADR 085: `save_subtitles` takes the format of the file, and the subtitle window can call it. Rust now
  applies the rule that one save runs at a time. The result can come from a file. The rule for a
  chosen name that gets the extension stays, and it also applies to JSON.
- ADR 091: the Subtitles button is always enabled. An import also gives a result, and that result has
  no engine and no language. The list names the videos. The window has a bar, a notice and a dialog.

### Out of scope

- The results in the project file, in an autosave entry or in the cache.
- One file for several videos, and an import that finds its video from the file.
- Other formats, such as WebVTT and ASS, and other encodings, such as GB 18030.
- A drop of a subtitle file on a window.
- An import of a file that has the times of the edited video.

## Rejected alternatives

- **The results in the project file.** That needs a new version of a released schema (ADR 010), and
  each autosave gets the text of each video. The user proposed files instead, and a file also moves
  the subtitles to another tool and back.
- **The results in the cache directory.** The user can clear the cache, and QuipClip can remove files
  from it (ADR 057). A file that the user corrected by hand must not go away in this way.
- **The dialogs in the main window.** The subtitle window can be on another display. A click there
  would open a dialog on a display that the user does not look at.
- **The Save Subtitles dialog in the subtitle window.** The dialog follows the segments, the settings
  and the presets of the main window. The second page would need all of that state. A menu needs only
  the list, and the answer gives the reason when a form is not available.
- **An event for the answer.** Tauri sends the payload of an event as source text of a script. The
  answer of a command is a response of the IPC, as the read of the list is.

## Consequences

- The user can export the subtitles before a quit, and import them after the next open of the video.
  A quit with no export still loses them.
- Each video needs its own file, and the user selects the video for each import.
- QuipClip does not know which video a file belongs to. After an import of the wrong file, the list
  shows the wrong text, and the user imports again.
- QuipClip cannot recognize a file that has the times of the edited video. An import of such a file
  gives wrong times when the edit removed a part of the video or changed the order.
- The subtitles of a file from another tool can differ from the text and the times in that file: an
  import removes the formatting, and it shortens cues that overlap. A later export writes the
  subtitles as QuipClip has them. An import never changes the file that it reads.
- The application must confirm these points on a real window: the file dialogs on the subtitle
  window, the level of that window on macOS while a file dialog is open, and the keys in the menus.
