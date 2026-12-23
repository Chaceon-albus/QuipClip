# 017. Cancel a running export when the application exits, and wait a bounded time

- Status: Accepted
- Date: 2026-09-06
- Deciders: capric98
- Amended by: ADR 027, ADR 043, ADR 046, ADR 049, ADR 050, ADR 055, ADR 056, ADR 059, ADR 061,
  ADR 069, ADR 085, ADR 093

## Context

ADR 016 gives the export a dedicated thread, a single-flight slot, and two guards. `ChildGuard`
kills and reaps the `ffmpeg` child on every path out of `run_export_process`, and
`PendingOutput` arms a cleanup guard that deletes the reserved temporary file on an early
return. Both guards are destructors.

A destructor does not run when the process ends. The export worker is a detached operating
system thread, and `tauri::Builder::run` returns when the last window closes. `main` then
returns and every thread dies without unwinding.

An audit found the result. A quit during an export leaves `ffmpeg` reparented and still
encoding at full processor cost, writing into a temporary file in the destination directory
that nothing will ever rename or delete. On macOS that file starts with a dot, so the file
manager hides it and the user sees only the missing disk space. Each quit during an export
leaves another one.

`process.rs` already names this class of fault: "an orphaned `ffmpeg` outlives both of those
guards and keeps encoding into a file they have already deleted." Here the file is not even
deleted.

ADR 016 does not cover a process exit. It reasons about a panic in the worker, which unwinds
and therefore runs the guards. An exit is a second path that no `?` and no `match` covers, and
unlike a panic it runs no destructor at all.

## Decision

The application handles `RunEvent::ExitRequested`. It cancels the active export through the
`ExportRegistry`, and it waits for the export slot to go free before the exit continues.

**A quit cancels the export. It does not refuse the quit.**

The user asked to close the application. Refusing that, or asking a question in a window that
is already closing, is worse than losing an encode that the user chose to abandon. A cancelled
export leaves no output, which is the same result the Cancel button gives.

**The wait is bounded. `EXIT_CANCEL_BUDGET` is 5 seconds, polled every 25 milliseconds.**

The wait has to cover one poll of the cancel flag by the export supervisor, the kill and the
reap of the `ffmpeg` child, the join of its two pipe reader threads, and the deletion of the
reserved temporary file. That sum is well under one second. Five seconds is far above it and is
still short enough that a quit reads as a quit.

(Added on 2026-10-03.) An export with video and audio runs two `ffmpeg` children (ADR 043). The
supervisor kills and reaps both on the cancel, and joins the reader threads of both, within the
same budget.

The budget is a limit, not a wait for completion. An exit that can be delayed without limit is
worse than an orphaned process, because only the user can end it, and the window is already
closing. Whatever has not finished at the deadline is left exactly as it would have been
without the handler.

(Changed on 2026-12-22.) On Windows, the exit of QuipClip ends its child processes (ADR 093). So
the encoder ends there also when the deadline passes. The temporary file and the work directory
can still stay.

The wait watches the slot, not the run identifier it cancelled. `ExportSlot` drops after both
the child guard and the reservation guard, so a free slot is the signal that the worker ran its
guards to completion.

(Changed on 2026-10-28.) The work directory of ADR 055 is also removed before the slot drops. On
Windows, its removal waits at most 511 ms in total, so it fits in the 5 seconds of the exit.

The handler blocks the event loop thread inline. It therefore does not call `prevent_exit`,
which would need a second path to resume the exit.

(Added on 2026-10-17.) The same handler kills each FFmpeg process of a preview remux window
(ADR 046). A remux window writes no file, so the handler gives it no part of the budget above.

(Added on 2026-10-28.) The same handler kills the process of an audio envelope job (ADR 056). The
job writes its cache file only at its end, with one atomic replace, so the handler gives it no
part of the budget either.

(Added on 2026-11-26.) The same handler cancels an Export Frame command that runs (ADR 069).
That command writes a temporary file beside its destination. So the handler waits for it as it
waits for an export, within the same budget: until its process ended and its temporary file is
gone.

(Added on 2026-11-05.) The same handler signals the cancel of the `ffmpeg` install of ADR 059,
and it does not wait. The install writes into its `bin` directory only by a rename, so the
handler gives it no part of the budget either.

(Added on 2026-12-21.) The same handler signals the cancel of a recognition of speech and of the
install of the speech model, and it kills a running probe of the Apple worker (ADR 085). It does
not wait for them. A recognition writes no output file, and the system frees its shared lock of
the model when QuipClip ends. The install changes a file of the model directory only by an atomic
replace of `fsutil`, so a kill leaves at most a temporary file, which the cleanup at start removes
(ADR 057). So the handler gives these jobs no part of the budget either.

(Added on 2026-12-22.) On Windows, the handler of `RunEvent::Exit` has one more step, after all
others (ADR 093). It refuses each later start of a child process, and it waits for the start that
is under way. A start takes a few milliseconds. The step uses what is left of the same budget, and
at least 500 ms.

(Added on 2026-10-27.) Exports can wait in a queue (ADR 049). The handler first closes the
queue: it refuses every later export and drops the exports that wait, with no event. Then it
cancels the running export and waits for its slot, as above. Without the close, the release of
the slot would start the next export, and the wait would watch an export that had just started.

(Added on 2026-10-27.) A run that prepares can now release its slot while a helper thread is
still blocked in a call to the file system (ADR 050). The helper starts no ffmpeg. It can hold a
reserved temporary file until its call returns, and an exit in that time can leave the file
behind. The 2-second grace of ADR 050 plus one poll fits inside `EXIT_CANCEL_BUDGET`.

## Consequences

- A quit during an export ends the `ffmpeg` child and removes the temporary file, in the
  ordinary case.
- A quit takes up to 5 seconds longer while an export runs. The interface shows nothing during
  that wait. A later unit can report it; this record does not require one.
- The cancel flag is read by the export supervisor between two polls, and by the command
  between preparation and the worker. An export still in preparation therefore stops at the
  first of those reads. (Changed on 2026-10-27: preparation runs on the export thread, which
  reads the flag between its steps and once more before the run starts (ADR 016).)
- The handler covers the event that Tauri raises when the last window closes. Whether the macOS
  application menu Quit item and `Cmd+Q` raise the same event is not established by reading, and
  `tauri.conf.json` configures no menu, so Tauri builds the default macOS menu whose Quit item
  ends in the `terminate:` selector. **This needs a manual check on macOS: start an export, then
  press `Cmd+Q`.** If that path does not raise `ExitRequested`, the orphan remains reachable on
  one of the two shipping platforms, and a later unit must handle the menu event or route the
  quit through the same wait.
- Nothing exercises the wiring above `cancel_active_export`. The tests call that function
  directly, because no test in this repository can start the application.
