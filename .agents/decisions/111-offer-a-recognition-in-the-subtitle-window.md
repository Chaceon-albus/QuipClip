# 111. Offer a recognition in the subtitle window

- Status: Accepted
- Date: 2026-12-29
- Deciders: capric98
- Amends: ADR 091, ADR 094, ADR 095, ADR 110
- Amended by: ADR 112

## Context

The subtitle window has the buttons Import… and Export (ADR 094). With no subtitle, it showed one sentence, which told
the user to import a file, or to select Recognize Speech… in the menu of a clip on the timeline. That menu is in
another window, so a new user did not find it easily.

On 2026-12-29 the user asked for a button there that leads to a recognition, and approved a design with four states:
no subtitle, several files, a recognition that runs, and a list with subtitles.

These facts limit the design:

- The Recognize Speech dialog, the engines, the results and the job belong to the page of the main window (ADR 085,
  ADR 091). The subtitle window has another web view, and it sees none of them.
- One recognition runs at a time, and it can run behind the editor (ADR 110).
- A list can have 100,000 rows. The progress of a recognition changes often, so it must not send the list again.

## Decision

### The four states

| State                   | The place of the list                                                           |
| ----------------------- | ------------------------------------------------------------------------------- |
| No subtitle, one file   | The guide: a title, a sentence and the button Recognize Speech…                 |
| No subtitle, more files | The guide. Its button opens a menu with the names of the files                  |
| A recognition runs      | The step, the name of the file, a progress bar, and the button Show Recognition |
| A list with subtitles   | The list, also while a recognition runs                                         |

The bar has the button Recognize Speech… in each state. With more than one file, it opens the same menu as the button
of the guide.

- **Recognize Speech…** is the first button of the bar, before Import… and Export. It is enabled while a file on the
  timeline has an audio track that a recognition can read. The item of a file with no such track is disabled. While an
  import or an export runs, the three buttons and the button of the guide are disabled.
- When no file on the timeline has audio, the guide says so, names the import, and has no button.
- With no clip on the timeline, the window asks the user to open a file, as before. It also does so while a recognition
  runs, because the user can remove the last clip during it.
- With a clip and no subtitle, the window waits for the first message about the recognition before it shows the guide.
  So it does not show the guide for a moment when it opens during a recognition.
- The minimum width of the window is 280 pixels, and the three English buttons need more. In a window that is too
  narrow for them, the button Recognize Speech… of the bar shows only its icon. Its tooltip and its accessible name
  keep the text. The three Chinese buttons fit, so they keep their texts. (Changed on 2026-12-30.) The bar also has
  the button Go to Current Time (ADR 091). As the window gets narrower, the bar first hides the label of that button,
  and then the label of Recognize Speech…. This applies to both languages. A new window is 400 pixels wide. It shows
  the four labels in Chinese. In English, Go to Current Time shows only its icon there.
- In a low window with a notice, the guide and the progress scroll.

### The request `recognize`

A click sends the new request `recognize` through `ask_main_window` (ADR 094). It holds the source id of the file, or
null for the recognition that runs. The main window opens its Recognize Speech dialog, comes forward and takes the
focus. The setup, the languages, the note about the subtitles to replace and the start are those of that dialog. The
subtitle window starts no recognition itself.

The main window answers `opened`, or `refused` with a reason:

| Reason          | Case                                                                                   |
| --------------- | -------------------------------------------------------------------------------------- |
| `busy`          | One of the cases below                                                                 |
| `notOnTimeline` | No clip on the timeline has the source                                                 |
| `noAudio`       | The source has no audio track to recognize                                             |
| `notRunning`    | The request has no source, no recognition runs, and there is no outcome to show        |

The answer is `busy` in these cases:

- The dialog is closed, and the main window takes no edit now (ADR 095).
- The dialog is open, and another dialog or a menu is over it, or a quit runs.
- The dialog is open for another file, and no recognition runs.

These rules hold for the request:

- The main window decides by its own state. The state that the subtitle window shows can be old, and the request can
  wait for the save of a field.
- While a recognition runs, each request opens the dialog on that recognition, also for another file, as the item of
  the menu of a clip does (ADR 110).
- When the dialog is open already for the same file, or on the recognition that runs, the main window only comes
  forward.
- A request with no source also shows an outcome that waits. A request for a file that a recognition can read shows an
  outcome that waits when it gave no subtitles, also when it is of another file. A new setup would drop that outcome,
  and the subtitle window does not say why there are no subtitles. In each other case, a request for a file starts a new
  setup.
- After a failure or a stop, the dialog offers Recognize again for the file that it names, when a recognition can read
  that file. After a recognition that found no speech, the user closes the dialog with Done, and selects Recognize
  Speech… again.
- A new setup is for the first clip of the file.
- At the close of the dialog, a dialog that opened meanwhile keeps the focus, as Save Subtitles… does. Otherwise the
  focus goes back to the element that had it at the open. When that element is gone, the focus goes to the menu of that
  clip, or to the menu File.
- The notice of the subtitle window gives the reason of a refusal, and the failure of a request. When only the answer
  got lost, the notice says that the window could not confirm the open. `notRunning` gives no notice: the recognition
  ended, and the message about its end is on its way.
- The request goes through the queue of the page (ADR 095, "The order"). So it saves an open field first, and the later
  requests of the page wait for its answer. The main window answers this request at once, so the page waits for 15
  seconds at most. A lost answer then stops no edit and no jump.

### The progress goes with the current row

The main window sends the current row in a message of its own, with the revision of its last list (ADR 091). That
message now also has `recognition`: null, or the recognition that runs with the name of its file, its step and its
percent. The steps are `starting`, `checkingAudio`, `recognizing` and `canceling`. The percent is that of the status bar
(ADR 110), or null for a step with no percent. `set_current_subtitle` and `read_current_subtitle` keep their names.

The rules of ADR 091 for the message fit the progress too. One message goes at a time, and after its answer only the
newest state goes. So a quick row of progress events does not fill the IPC.

The page shows the recognition of a message when it has the list of that revision, or a newer one. A recognition that
changes the list gives a new list and the state null at the same time, and the two calls run on different threads. The
page therefore waits for the list, and does not show the guide for a moment between the progress and the subtitles. A
cancel, a failure, and a recognition with no speech can leave the list as it is. The state null then comes with the
revision of the list that the page has, and takes the progress away at once.

ADR 091 sent a message that failed again only after the next change. After the end of a recognition, that change can
stay away, and the window would show the progress until then. So these rules replace that one:

- A timer sends a message again after its failure. The first delay is 1 second. It doubles after each failure in a row,
  up to 30 seconds, and it ends when the window closes. A change that leaves the content of a failed list as it is does
  not send that list again, because each progress event would otherwise send all rows.
- A message with no answer after 15 seconds failed. A lost answer then does not stop the later messages.
- Each message with a current row has a number, which rises. Rust drops a message whose number is not higher than that
  of the stored one. The IPC of Tauri can send a failed call a second time, so an old progress could otherwise replace
  the end of a recognition. For the same reason, Rust drops a current row whose list is older than the last open, and an
  open builds a window only when its revision is higher than that of each open before it.
- An open also failed with no answer after 15 seconds. An open that failed with no answer of Rust does not end the
  updates, because the window can be open. An update that finds no window ends them. When the open answers later that it
  worked, the updates start again with a new list.
- The page reads the current row every 5 seconds, also with no event. The event can get lost: its subscription can fail,
  and Tauri does not report that the script with the event failed. The page reads the list in the same way, but only
  while it has no list, or while the current row belongs to a newer list. A read with no answer after 15 seconds failed.

The list names for each file whether a recognition can read it (`canRecognize`).

### Out of scope

- The outcome of a recognition in the subtitle window. After a failure, the window shows what it would show with no
  recognition: the list, the guide, or the sentence that asks for a file. The dialog or the status bar of the main
  window shows the failure.
- Cancel in the subtitle window. The button shows the dialog, which has Cancel.

## Rejected alternatives

- **The dialog in the subtitle window.** It needs the state of the engines, the settings, the results and the job. All
  of that belongs to the other page.
- **A start with no dialog.** The user selects the language in the dialog, and the dialog says that the recognition
  replaces subtitles.
- **The progress in the list.** Each new percent would send all rows again.
- **A command and an event for the progress alone.** They would need the rules of the current row a second time: the
  floor of a page load, the wait for the list, and one message at a time.

## Consequences

- The user can start a recognition from the window that shows its result.
- After a failure of the IPC, the subtitle window gets the newest state without a change in the main window.
- An open subtitle window reads one small value every 5 seconds.
- When the IPC of Tauri sends a request `recognize` a second time, the main window takes it as a second click. It can
  then open a setup, and drop the outcome of a recognition that gave subtitles meanwhile. The page has stored those
  subtitles by then. The requests of ADR 094 and ADR 095 can also come twice, and this record does not change that.
- The main window can cover other windows when it comes forward. The subtitle window stays above it (ADR 091), and it
  can cover a part of the dialog. The user can move it.
- The dialog, the focus of the two windows and the progress must be confirmed in the real application, on macOS and on
  Windows.
