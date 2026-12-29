# 027. Confirm a close or a quit that would lose work

- Status: Accepted
- Date: 2026-09-23
- Deciders: capric98
- Amends: ADR 017
- Amended by: ADR 038, ADR 049, ADR 052, ADR 072, ADR 073, ADR 089, ADR 095, ADR 110

## Context

Version 1 writes no project file. The segments live only for the session. A click on the
close button, `Alt+F4`, the red window button or `Cmd+Q` therefore removes every marked
segment at once, with no warning.

ADR 025 lets an export continue while its dialog is hidden. A user who forgets the hidden
export can now close the window during a long encode. ADR 017 then cancels the export, and
the encode is lost.

The Settings dialog can also hold an unsaved preset draft. A close drops it.

ADR 017 says: "A quit cancels the export. It does not refuse the quit." It chose this
because the window was already closing and there was no way to ask. The user now asked
for a confirmation, and the frontend can ask before the window closes.

## Decision

A close or a quit asks for a confirmation when it would lose one of these:

- one or more segments, or a pending In point, of the open source;
- an export that is preparing, running or finishing, or that failed to stop and still
  encodes (ADR 025);
- an unsaved preset draft in the Settings dialog.

(Changed on 2026-10-27.) The list gains exports that wait in the queue, and submissions to the
queue that have no answer yet (ADR 049). A quit drops them without a start, so the prompt gains one line with
their number, after the line of the running export. A waiting export that the user already asked
to remove does not count.

(Changed on 2026-10-02.) Settings is its own window (ADR 038). It sends the name of an unsaved
preset draft to the main window, and the quit guard reads that mirror. The quit prompt brings the
main window forward. Closing the Settings window with a draft asks in that window.

(Changed on 2026-12-23.) The list gains the changes of subtitles that no file has (ADR 095).

(Changed on 2026-12-29.) The list gains a speech recognition that runs (ADR 110).

When nothing would be lost, the close or the quit continues at once, with no dialog.

### One path for every way to close

Every way to close goes through the same frontend decision.

1. **The window close.** The close button, `Alt+F4` and the red window button raise the
   close request of the window. The frontend listens with `onCloseRequested`. It always
   cancels the request, and then runs the decision.
2. **The application quit.** On macOS the default Quit item sends `terminate:`. With tauri
   2.11 and tao 0.35 that raises only `RunEvent::Exit`, which cannot be prevented, and not
   `ExitRequested`. The application therefore supplies its own macOS menu: the default
   menu, with the Quit item replaced by an item on `Cmd+Q` that calls `exit(0)`, and with
   the Show All item that the default menu leaves out. (Changed on 2026-09-24: the menu
   also has Settings, Open Media and Export, as ADR 026 states.) The `exit(0)` call
   raises `ExitRequested`. While a window is open and the quit is not confirmed, Rust calls
   `prevent_exit` and sends an event to the frontend. The frontend then runs the decision.
3. **The decision.** If nothing would be lost, the frontend calls the `confirm_quit`
   command at once. Otherwise it shows a confirmation dialog that names what would be lost.
   Cancel is the default button. Quit calls `confirm_quit`.
4. **`confirm_quit`.** Rust marks the quit as confirmed and calls `exit(0)`. That raises
   `ExitRequested` again. The quit is now confirmed, so Rust does not prevent it, and the
   ADR 017 handler cancels the export and waits its bounded time.

When no window is open, Rust never prevents the exit. The frontend could not answer.

The Dock Quit, a logout and the Windows end of session still raise only `RunEvent::Exit`.
No dialog can run there. The handler of `RunEvent::Exit` therefore also cancels the export
and waits, as ADR 017 does. Both handlers share one deadline, so an exit that passes
through both still waits at most 5 seconds in total.

### Replacing the open video

(Changed on 2026-10-28.) ADR 052 removes this dialog. An import now adds a clip to the
sequence and replaces nothing. The new action Clear Timeline removes every clip and every
segment, and it asks first when segments exist. The rest of this section describes the old
behaviour.

Opening another video while the open one has segments also asks first: File > Open Media,
`Cmd+O` or `Ctrl+O`, and a file drop. The segments stay with the old source, and they come
back when the user opens that file again, so the dialog says that. It does not say that
they are lost.

The dialog does not appear when the chosen file is the file that is already open, compared
by its path. A pending In point is lost on a replace, so the dialog names it when segments
also exist. A pending In point alone does not ask, because one key sets it again. If the
file changed on disk and the user opens it again by the same path, the import makes it a
new source with no dialog. The old segments do not fit the changed file.

### What this changes in ADR 017

ADR 017 still cancels a running export on exit and waits at most 5 seconds. The sentence
"It does not refuse the quit" no longer holds: a quit that would lose work is refused once,
until the user confirms it. The handler also calls `prevent_exit` now, which ADR 017 did
not.

(Changed on 2026-11-26.) QuipClip can save a project (ADR 072). The test for one or more
segments becomes the test for changes to save: a project with a file that is modified, or a
project with no file and one or more segments. With such changes, the quit dialog is the save
prompt, with Save, Don't Save and Cancel, and it lists each other loss of this record. When
the user confirms a quit dialog, the quit reads the losses again, and the dialog shows again
for a loss that it did not list. A request to quit stops an open of a project that has not
changed the session yet.

(Changed on 2026-11-27.) QuipClip writes a recovery file (ADR 073). `confirm_quit` carries the
token of the recovery session of the page, and it removes the recovery file of that session
before it ends the application. Before the quit guard reads the losses for the last time, it
waits until the recovery line of the page is empty, for 2 seconds at most. An exit that cannot
ask removes nothing, so the next start offers its recovery file.

## Consequences

- A close with segments, an active export or an unsaved preset draft shows one dialog. A
  close with nothing to lose closes at once.
- `Cmd+Q` and the menu Quit on macOS reach the same dialog through the custom Quit item.
  This closes the open question in ADR 017: the default Quit item did not raise
  `ExitRequested`, so it skipped the export cancel. A manual check in the built `.app` must
  confirm the new path, first with an export running.
- The window hides before the bounded wait of ADR 017, so it does not stay on screen,
  frozen, for up to 5 seconds.
- If the web view stops answering, the window close does nothing, because the frontend
  owns the decision. The user can still force the application to quit through the
  operating system.
- The window needs the `core:window:allow-destroy` permission only if the frontend closes
  the window directly. With `confirm_quit`, Rust ends the application, so the frontend does
  not destroy the window.
