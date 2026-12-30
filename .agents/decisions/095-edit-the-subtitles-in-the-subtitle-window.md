# 095. Edit the subtitles in the subtitle window

- Status: Accepted
- Date: 2026-12-23
- Deciders: capric98
- Amends: ADR 007, ADR 027, ADR 045, ADR 052, ADR 072, ADR 085, ADR 089, ADR 091, ADR 094
- Amended by: ADR 110, ADR 111

## Context

A recognition of speech makes mistakes. It writes a wrong word, or it writes words where nobody speaks.
The user can now read the subtitles in the list of the subtitle window (ADR 091), but QuipClip has no way
to correct them. On 2026-12-23 the user asked for an edit of the text by hand.

Three facts decide the design:

- The main window is the only owner of the results. The subtitle window can ask it to change something,
  and it gets an answer (ADR 094).
- The subtitle window sends Undo and Redo to the main window (ADR 091). A user who corrects a text and
  then presses Undo expects the old text. An Undo that only knows the timeline would change the segments.
- The results live for the session only. A recognition can run again, but the corrections of a user cannot
  come back in that way.

## Decision

### The edit in the list

The menu of a subtitle gets two items after **Go to This Subtitle**: **Edit Text** and **Delete**. The key
`F2` edits the selected subtitle, and `Delete` and `Backspace` delete it. These keys do the same with a
segment in the main window (ADR 026, ADR 065). With no selected row, the three keys do nothing. When the
selected row is not in view, the list first scrolls to it.

**The field.** An edit opens a text field in the row, in the place of the text. The field holds the text,
with the cursor at its end. The time of the row stays. The row grows with the text.

- Enter saves. Shift+Enter starts a new line. Escape closes the field, and the text stays as it was.
- While an input method composes a text, Enter and Escape belong to the input method.
- Each other key belongs to the field, so the page sends no action to the main window. Undo and Redo then
  act on the typing.
- The field also saves when the focus goes to another part of the window, and when a scroll of the user
  takes the row out of the document. When a new size of the window or of a row does that, the list goes back
  to the row. The user can be in the middle of the text then, and a field with no text deletes the subtitle.
- When the text did not change, the field closes and sends nothing.
- When the window loses the focus, the field stays open. The user can play the video in the main window and
  come back.

One field is open at a time. After it closes, the list has the focus again, unless the user moved the focus.

**The pointer.** A press of the left or of the right button on a row selects that row at once, and it saves
an open field. The rows can move between the press and the release, because an answer or a new list can come
in that time. On Windows, the menu of a right click opens at the release. So that menu is for the subtitle of
the press, and a double click goes to the subtitle of its first press. When the list does not have that
subtitle any more, no menu opens, and the double click does nothing. A menu that a key or a finger opens has
no such press, so it is for the subtitle at its place.

**The playback and the list.** An edit does not change the playback. While the field is open, the list does
not scroll to the current subtitle, as while the menu of a row is open (ADR 091). It scrolls only to keep the
field in view. When such a scroll brings a part of the current row into view, the list follows again. It never
ends the following. The button Go to Current Time is disabled while the field is open, because the list stays
at the field. (Changed on 2026-12-30.) Before, that button was over the list, and it was not there while the
field was open.

**The same cue.** Each recognition and each import gives its subtitles a number. An edit, an Undo and a Redo
keep it. (The number in the question of an import is another one. It names one stored result, so each edit
changes it.) The list has the number of the subtitles for each clip. A cue is the same one only with the
same clip, the same number, the same start and the same end. So an edit never changes the subtitles of
another audio track, or of a later recognition, that have a cue with the same times.

While the field is open, it stays on the same cue, with the text that the user typed. An Undo in the main
window can change the text of that cue in the meantime. A save of the field then still writes the text of
the field, as one more step, so Undo gives the other text back. When a new list does not have that cue, the
field closes and the typed text goes away with it. When that text was new, a notice says that QuipClip could
not change the subtitle. The notice says only what happened, because an Undo can bring the row back.

**A deletion** asks no question, because Undo brings the subtitle back. A key that the user holds deletes one
subtitle. When the answer or the new list comes, the next row that is left gets the selection. When no row
is left after the deleted one, the nearest row before it gets the selection.

### The change in the main window

The subtitle window sends the new request `edit` with `ask_main_window` (ADR 094). The request names the cue
by the id of the clip, the number of the subtitles, the start and the end. It also holds the new text. A
deletion has no text.

The main window takes the result that the source of the clip has now, and the cue in it. It cleans the text
by rule 1 of "The cues of the two formats" of ADR 094. A text that is then empty deletes the cue. It then
stores a new result in the place of the old one. The key, the engine, the language, the times and each other
cue stay the same.

The answers are:

| Answer    | Meaning                                                                                 |
| --------- | --------------------------------------------------------------------------------------- |
| `edited`  | The subtitles have the change. An edit that gives the same text changes nothing         |
| `gone`    | The clip is not on the timeline, or its subtitles have another number or no such cue    |
| `tooLong` | The clean text has more than 1,000 characters, the limit of `save_subtitles` (ADR 085)  |
| `busy`    | The main window takes no edit now                                                       |

The preview, the list, Save Subtitles and an export then use the new text. Two clips of one video have the
same result, so the change shows in both. A video whose last cue goes away has no subtitles.

**When the main window takes an edit.** It answers `busy` while a dialog, a menu or a file dialog is open in
it. It then takes no jump and no action either (ADR 091). It also answers `busy` while a drag trims the edge
of a segment (ADR 030), and from the start to the end of a quit, of the open of a project, of Continue and of
Clear Timeline. So these points are true:

- Undo works at each time at which an edit works.
- No edit comes between a question about lost work and the loss.
- A recognition stores its result only while its dialog is open. So its end replaces no edit that came after
  its start. (Changed on 2026-12-29, ADR 110: a recognition can run with its dialog closed. While it runs, the
  main window refuses an edit of the subtitles of the same audio with the answer `recognitionRuns`.)

An import has no such rule (ADR 094). Its cues are in a file, and the user can import them again.

**After the answer:**

- After Enter, the field takes no input until the answer comes. `edited` closes it, and the row shows the new
  text from that moment.
- `edited` has a revision. The main window made each list with that revision, or with a higher one, after the
  change. It sends the first of these lists before it answers. While it opens the subtitle window or brings it
  forward, it sends no list (ADR 091), so that list goes after the open. When the answer comes before the list,
  the page shows the change itself until the list comes. It drops each older list, because an older list would
  take the change back for a moment. When the user closed the subtitle window in the meantime, no page reads
  the answer, so its revision says nothing.
- `gone` closes the field, and the notice says that the row of the subtitle was removed from the list.
- After `tooLong` and `busy`, and after a request that failed, the field stays open with the typed text. The
  notice of ADR 094 gives the reason. When the row is no longer in the document, the list goes back to it.
  When the list does not have the cue any more, the field closes too.
- A deletion that gets one of these three answers changes nothing, and the notice gives the reason.
- The new list can come before the answer. When it does not have the cue of the edit that runs, no notice
  comes, because the answer decides.

**The order.** An action goes to the main window in one step, and an edit goes in two. So an Undo could
arrive before the edit that the user made first, and it would undo another step. While an edit or a deletion
runs, each later request of the page waits for its answer: a jump, an action, an edit, a deletion, an import
and an export. After `edited`, they run in their order. After another answer, the page drops them.

A key acts on the subtitle that is selected at the press, also when its request waits. When the list still
has that subtitle and a deletion of it did not end yet, the key acts on the one that gets the selection after
it. So three quick presses of `Delete` delete three subtitles.

An `F2` that waits opens the field only after the answer. Until then, a key without Ctrl or Cmd does nothing,
because the user can already mean it for the text. Without this rule, a Backspace would delete the subtitle.
A press of the pointer on a row, a menu that opens, and a later request drop the open of that field.

A jump names a row of one list, and the main window takes it only for its newest list (ADR 091). So a jump
after an edit also waits for the list that has the edit, and the requests after the jump wait with it. When
that list does not come in one second, the page drops the jump and goes on.

While an import or an export runs, the page starts no edit and no deletion. The two items of the menu are
then disabled. When the turn of a deletion that waits comes in that time, the deletion does nothing, and the
page drops the requests after it. The user made them for a list without that subtitle.

### Undo and Redo

Each edit and each deletion is one step of the undo history of the timeline (ADR 007). Undo and Redo go
through the steps of both kinds in their order, from each window. A new step of one kind removes the steps of
Redo, as before.

- The step of a subtitle changes only that result. It does not change the clips or the segments. It holds no
  selection, so it does not restore one (ADR 045).
- Undo and Redo of such a step do not need a preview that is ready. The condition of the other steps stays
  (ADR 026, ADR 072).
- A project is not modified by such a step (ADR 072), and the step starts no autosave (ADR 089). The project
  file and the autosave hold no subtitles.
- When a recognition or an import stores another result under the same key, the steps of the old result leave
  the history. So each step that is there changes something.
- Clear Timeline still removes all results (ADR 091). Its step holds them, so its Undo now brings them back
  with the clips and the segments, and its Redo removes them again. When an audio has a newer result by then,
  the newer result stays.

### The changes that no file has

The state of a subtitle is its text, or that the user deleted it. For each subtitle, QuipClip knows two more
states: the one that the recognition or the import gave, and the one that the last export of that subtitle
wrote. A subtitle has a **change that no file has** when its state is neither of the two. Subtitles with no
cue left have no such change, because a file could hold nothing of them.

An export of Original video writes the state of each subtitle of the video. An export of Edited video writes
the state of the subtitles that the marked segments give to the file, by the rule of ADR 091. A deleted
subtitle counts as written when that rule would take it.

An Undo or a Redo in the main window can come while an export of the subtitle window runs. When the export
ends, a subtitle can then have a state that is not in this file, but that an export before it wrote. That
state still counts as written, until a later export of the subtitle. So the end of an export never adds a
change that no file has. An answer that the user gave before that end stays valid.

QuipClip names these changes before it drops them:

- **Quit.** They are one more loss of the quit (ADR 027). The dialog has a line with the number of the
  videos that have them. A video counts once, also when the subtitles of two of its audio tracks have such
  changes. A video that is no longer on the timeline does not count, as its segments do not count.
- **The open of a project and Continue** (ADR 072, ADR 089). When the project has work to lose, the save
  prompt gets that line. Otherwise a plain dialog has the line, with the buttons **Open** and **Cancel**, or
  **Continue** and **Cancel**. The answer of that dialog changes nothing in the autosave of the project.
- **A new recognition and an import.** The Recognize Speech dialog says that the new subtitles replace the
  current ones (ADR 091), and the question of ADR 094 does the same. Both then also name the changes. When
  the question of an import named none and the subtitles have some by then, the import asks again.

In a save prompt, the line also says that the project file does not hold the subtitles. An answer covers the
changes that its prompt counted, so after Save the action goes on and drops them. When the subtitles have
other changes by then, for example after a Redo during the save, the action asks again. An Undo of one of
the changes needs no new question.

An export in the other window can end while a prompt or a question is open. The text does not follow it, so
it can name changes that a file has by then. The answer stays valid.

Clear Timeline does not name the changes, because its Undo brings the subtitles back.

QuipClip still drops subtitles with no such change without a question, as ADR 091 decides.

The main window must know that a file was written. Its own dialog knows it. The answer to an export of the
subtitle window therefore gets a number, and the subtitle window sends the new request `exported` with that
number after a successful write. The main window keeps the facts of one export only, the last one that
started. When the report fails, the changes still count as changes that no file has, so the prompt still
comes.

### Changes to other records

- ADR 007 and ADR 045: the undo history also holds the edits of subtitles. Such a step holds no selection.
- ADR 027, ADR 072 and ADR 089: the prompts name the changes of subtitles that no file has.
- ADR 052 and ADR 091: Undo of Clear Timeline also brings the subtitles back.
- ADR 085 and ADR 091: an edit of the text of a cue, and the deletion of a cue, are now in scope.
- ADR 091: the menu of a subtitle has three items. `F2`, `Delete` and `Backspace` belong to the list. An open
  field is one more reason for the list not to scroll by itself. A new list that comes while the page waits
  for its own edit does not close an open menu. A right click on another row saves the field and opens the
  menu, and the list with that edit would close it at once. The menu closes when the new list does not have
  its subtitle.
- ADR 094: `ask_main_window` has the requests `edit` and `exported`. The answer to an export has a number.
  The answer that starts the question of an import says whether the subtitles have changes that no file has,
  and **Replace** sends that fact back.

### Out of scope

- A change of the times, a new subtitle, a split and a merge.
- A search, and a replacement of a word in all subtitles.
- An edit on the preview.
- A key that plays the video while the field is open.
- The subtitles in the project file or in an autosave entry (ADR 094).

## Rejected alternatives

- **A dialog for the text.** It covers the list and the text around the subtitle, and that text helps the
  user to correct a word.
- **An edit with a double click.** A double click goes to the subtitle (ADR 091).
- **An Undo of its own for the subtitle window.** Undo in that window already undoes a mark of the timeline.
  Two histories would need a rule for the newer step, and the same key would do different things in the two
  windows.
- **A question before a deletion.** The user removes many wrong subtitles one after another, and Undo is
  there.
- **An edit that needs the revision of the list.** A move of a clip, or another timecode format, gives a new
  list, and the edit would fail for no reason of the user.
- **An edit while a dialog of the main window is open.** Undo does nothing then. The dialog can also be the
  question about the work that QuipClip drops.
- **An export of Edited video that writes all changes.** A user who exports the subtitles of one segment would
  lose the corrections of the rest of the video with no question.
- **A prompt for each result that no file has.** It would come at each quit after a recognition, also when the
  user made nothing by hand.

## Consequences

- The user can correct the subtitles, and an export writes the corrected text.
- The corrections last for the session, as the results do. A crash of QuipClip loses them.
- A close of the subtitle window, or a quit, while a field is open drops the text in the field.
- The user cannot edit a subtitle while a dialog of the main window is open, for example during the
  recognition of another video.
- After a change of the audio track, Undo can change the subtitles of the other track. The list does not show
  that change.
- The order of the requests holds for the subtitle window. An Undo in the main window that comes in the
  moment before the main window takes an edit undoes the step before that edit.
- QuipClip does not look at a file after its export. A user who deletes the file, or replaces it with another
  one, gets no prompt for the changes that it had.
- The application must confirm these points on a real window: the field with an input method on macOS and on
  Windows, and the focus after a click in the other window.
