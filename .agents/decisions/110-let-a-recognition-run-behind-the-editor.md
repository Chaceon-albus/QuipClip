# 110. Let a recognition run behind the editor

- Status: Accepted
- Date: 2026-12-29
- Deciders: capric98
- Amends: ADR 025, ADR 027, ADR 085, ADR 091, ADR 095
- Amended by: ADR 111, ADR 121

## Context

The Recognize Speech dialog is modal, and each close of the dialog canceled the recognition that ran (ADR 085). So the
user could not edit during a recognition. An export continues behind the editor, and the status bar shows it
(ADR 025). On 2026-12-29 the user asked for the same behavior for a recognition, in the same place of the status bar.
The user chose a version with no queue: one file at a time.

Rust needs no change. A recognition runs on a job thread, in a slot of its own, and it can run during an export
(ADR 085).

The modal dialog also protected the work of the user. These rules depended on it:

- ADR 095: a recognition stored its result only while its dialog was open. The main window takes no edit of a subtitle
  while a dialog is open. So the result replaced no edit that came after the start.
- ADR 091: the open of a project, Continue and Clear Timeline remove the results. A recognition that ends after one of
  these events keeps no result.
- ADR 027: the quit prompt did not name a recognition.
- ADR 091: with no choice of the user, the Save Subtitles dialog selects Edited video when it is enabled. Else it selects
  Original video, with the first video that has subtitles. An import could change that selection while the dialog was
  open (ADR 094). A recognition could not, because it could not end at that time.

## Decision

### The dialog and the recognition have separate states

The store of the dialog holds `open`, and apart from it the phase of the recognition:

| Phase       | Meaning                                                                                     |
| ----------- | ------------------------------------------------------------------------------------------- |
| `idle`      | No recognition runs, and no outcome waits                                                   |
| `running`   | A recognition runs                                                                          |
| `canceling` | The page asked for the cancel, and waits for the end of the job or the refusal of its start |
| `ended`     | The recognition finished or failed, or the page stopped it                                  |

- A close hides the dialog while the phase is `running` or `canceling`. The recognition continues. In the other
  phases, a close also changes the phase to `idle`. The close button, Escape, Close, Done and **Run in Background**
  use this rule.
- **Cancel** is the only control of the dialog that cancels a recognition. A press outside the dialog still does
  nothing.
- While a recognition runs, the footer has Cancel and Run in Background. The name of the close button is then "Hide
  (recognition continues)".
- A recognition that ends behind the editor keeps its outcome in the phase `ended`. The outcome goes away when the user
  opens the dialog and closes it, dismisses the outcome in the status bar, or opens the dialog for a new recognition.
- After Cancel, an open dialog goes back to the phase before the start, as before. After a close, no older outcome
  comes back.
- Rust sends the end of each job that it accepted, but a message can get lost. Before this record, a close of the
  dialog ended the wait for it. Now the page stops waiting 10 seconds after the cancel. A later message of that job
  cannot change the phase, and the page stores no result of it. A late end of a job of `appleSpeech` still asks for a
  read of the state of the engines (ADR 085).

One recognition runs at a time. While the phase is `running` or `canceling`, each enabled item Recognize Speech… opens
the dialog on that recognition, also the item of a clip of another file. The dialog names the file. In the other
phases, the item starts a new setup. The item of a clip with no audio stays disabled (ADR 091).

(Changed on 2026-12-29.) By ADR 111, the subtitle window can open the dialog too. It shows the progress of the
recognition while the timeline has a clip and no subtitle.

### A finished recognition offers no Recognize

After a recognition finished, the dialog showed Save Subtitles…, Close and Recognize, and the note that a new
recognition replaces the subtitles. The user found the three buttons confusing. The finished dialog now has the form
of a finished export:

- The footer has **Save Subtitles…** and **Done**. Done closes the dialog and is the default button.
- The dialog shows the engine, the language and the duration of the recognition that finished, with no list of the
  languages. It shows no note about a new recognition, and no reason that offers no Recognize.
- To recognize the file again, the user selects Recognize Speech… in the menu of the clip again. That dialog says that
  a new recognition replaces the subtitles.

After a failure or a stop, the dialog still offers Recognize, so the user can try again.

### The dialog checks that the file is on the timeline

The user can remove the clips of the file during a recognition, and then open the dialog on its outcome. The dialog
offers no Recognize while no clip on the timeline has the source. It says so with the new reason `notOnTimeline`, the
first in the order of the reasons.

### The end of a recognition replaces no change that the dialog did not name

While a recognition runs, the main window refuses an edit or a deletion of a subtitle of the audio that the
recognition reads. The answer is the new block `recognitionRuns`, and the notice of the subtitle window gives the
reason. ADR 094 already refuses an import for the same reason. The subtitles of another file, or of another audio
track, take an edit as before.

Undo and Redo stay available. They can give the audio of the recognition changes that no file has (ADR 095). For
example, Undo of Clear Timeline brings corrected subtitles back. When the subtitles had such changes at the start, the
dialog said that the recognition replaces them, and the recognition continues. Otherwise, the page stops the
recognition at once. The outcome is `discarded`, and the text names Undo and Redo.

### A removal of the results stops the recognition

The open of a project, Continue and Clear Timeline cancel the recognition that runs, because the page cannot store its
result. The outcome is `discarded`, whatever the end of the job says. The status bar shows it as "Speech recognition
stopped", and the tooltip and the dialog give the reason. These events ask no new question.

Redo of a Clear Timeline does the same when that clear removed results. When it removed none, Redo removes nothing
(ADR 095), and the recognition continues. Its result then waits in the session for an Undo or a new import of the file.

A change of the audio track does not stop the recognition. The result belongs to the track that the recognition read
(ADR 091), and shows when the user selects that track again. So the texts of a recognition name the audio track that was
selected at its start.

A removal also drops an outcome that waits behind the editor, because its subtitles or its file belong to the old
timeline. An open dialog keeps the outcome that it shows.

### The quit prompt names the recognition

A running recognition is one more loss of a quit. The prompt has the line "The speech recognition will stop." A
recognition that the page already canceled is no loss. The loss has the number of the recognition. So the answer to a
prompt does not cover another recognition that the user starts while the save of that prompt runs.

### Save Subtitles keeps its selection

A recognition can now end while the Save Subtitles dialog is open. So a change of the results no longer changes the
selection of that dialog. This rule also applies to an import of the subtitle window (ADR 094):

- The dialog fixes the first video that has subtitles at its open.
- The selected form stays selected while it is enabled. For example, a recognition can give the marked segments their
  first subtitles. That enables Edited video, and the selection stays on Original video.
- When the change disables the selected form, the dialog selects the other form. A later change of the results does not
  select the first form again.
- A save that the user started keeps its form, also when it ends with no file.

The end of the read of the settings can still change the selection (ADR 091).

### The status bar shows both tasks

The status bar shows a recognition in the place of the export indicator, with the same form: a bar and a percent while
it runs, and then its result with a dismiss control. It shows while the dialog is closed and the phase is not `idle`.
A click opens the dialog on the recognition.

- With one task, that task has the place alone. With both, the export comes first and the recognition is at its right.
- The percent rounds down and stops at 99 until the end. There is no time estimate.
- A live region announces the result once, and no progress.

The two indicators share their frame: the entry, the separator, and the rule that keeps the focus when the content
changes.

### The Dock, the task bar and the request for attention

The window has one progress bar, and the export comes first (ADR 025). The bar shows a recognition only while the state
of the export is None:

| Phase                                                    | State of the bar               |
| -------------------------------------------------------- | ------------------------------ |
| `idle`, and `ended` with an outcome other than a failure | None                           |
| `running` before the first percent of the recognition    | Indeterminate                  |
| `running` with that percent                              | Normal, with the whole percent |
| `canceling`                                              | Indeterminate                  |
| `ended` with a failure                                   | Error, with 100 percent        |

The check of the audio reports a percent of its own. The bar has no text, so it stays indeterminate during that check,
as for an export (ADR 097).

While the state of the export is Error, the bar does not show a recognition. ADR 025 says when an export shows an
error.

When a recognition finishes or fails while the window does not have the focus, the page requests attention once, as for
an export. A recognition that the user canceled, or that the page stopped, requests none.

ADR 121 lets an MCP client start a recognition in the background.
The user can stop it in the editor.

## Consequences

- The user can edit, play and export during a recognition.
- Fun-ASR-Nano uses most of the GPU (ADR 085). The preview and an export can be slower during a recognition. This was
  not measured.
- A reload of the page still cancels the recognition. An export survives it (ADR 051).
- An edit of the subtitles of a file has to wait until the recognition of that audio ends.
- A user who wants to recognize several files starts them one after another. A queue can come later.
