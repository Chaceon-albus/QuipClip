# 089. Keep the latest work of each project as an autosave

- Status: Accepted
- Date: 2026-12-20
- Deciders: capric98
- Amends: ADR 027, ADR 072, ADR 073
- Amended by: ADR 095, ADR 121

## Context

ADR 073 writes the recovery file `current.json` a short time after each change, while the
project has changes to save (ADR 072). A quit that the user confirmed removes the file. After an
exit that did not ask, the next start offers the file in the recovery prompt.

A quit and the open of a project show the save prompt of ADR 072 when the project has changes to
save. A project with no file has changes to save when the sequence has one or more segments. The
quit also asks for a pending In (ADR 027).

The user cuts recordings and often saves no project file. Each quit then asks, and the answer
"Don't Save" drops the work for good. The user asked for an autosave:

- QuipClip keeps the work of the last projects in its own directory, so a quit does not ask
  about work that is not saved. A quit still asks when the project has a file and the user
  changed it after its last save.
- When a later start imports the same video, QuipClip finds the autosave of that video and asks
  whether to continue it.

The user chose these points:

1. QuipClip keeps the latest state of the last n works, not n versions of one work. n is a
   setting of the General tab. Its default is 20.
2. The recovery prompt at the start goes. The match at an import, and a list of the autosaves
   in the File menu, replace it.
3. The quit does not ask for a pending In.
4. The open of a project does not ask for the work of a project with no file. Clear Timeline
   keeps its prompt, because Undo can take it back.
5. When the autosave that an import finds is the saved state of a project file, Continue opens
   that project file.
6. The open of a project file finds an autosave of that file that is newer than the file and
   not saved. It asks whether to continue the autosave. Continue keeps the file, and the project
   is then modified.

## Decision

### What does not change

These parts of ADR 073 stay:

- the directory `recovery` in the application data directory
- `owner.lock`, and the rule that only the owner uses the directory
- the session of a page and its token
- the recovery line and the sync
- rules 1, 2 and 4 of "When the page writes the file"
- the end of the recovery in a quit that the user confirmed.

The open of a project (ADR 072) keeps its steps, its strict check of each source and its project
dialog. As in ADR 073, QuipClip does not keep a version of a project file that another process
or application replaced while the session had no changes to save in it. An entry can hold such
a version by chance, and the rules below can then remove it as stale. Clear Timeline asks as
before (ADR 072), with the changes to save of ADR 072. The title of the window does not change.

### The autosave entries

An **autosave entry** is a file `entry-<id>.json` in the directory `recovery`. `<id>` is 16
lowercase hexadecimal digits. An entry is a JSON document:

```jsonc
{
  "recoveryVersion": 2,
  // The canonical path of the project file, when the project had a file. Else null.
  "file": "/Users/me/Cuts/Stream.qcproj",
  // The revision of that file that the session last opened or saved, or null with no file.
  "fileRevision": "3f7a…c2e1",
  // The proposed path of a project with no file (ADR 073, "The restore"), or null.
  "proposedPath": null,
  // True when the project had the file `file` and was not modified (ADR 072).
  "saved": false,
  // The document of ADR 072, as a save makes it, with no `relPath`.
  "project": { "schemaVersion": 1, "sources": [], "clips": [], "segments": [] },
}
```

The backend validates an entry as ADR 073 validates a recovery file, with the same size limit.
A read also accepts `recoveryVersion` 1, the recovery file of ADR 073. It reads its
`projectPath` as `proposedPath`, with `file` and `fileRevision` null and `saved` false. The
backend writes an entry
as a save writes a project file (ADR 015). The **time** of an entry is the modification time of
its file.

The **revision of a project file** is the SHA-256 digest of its bytes, as 64 lowercase
hexadecimal digits. The page keeps it as it gets it and compares it only for equality.
`load_project` answers the revision of the bytes that it read. A save answers the revision of the
bytes that it wrote. The project of ADR 072 keeps the revision with its file. Two files with the
same revision hold the same bytes, so the revision does not depend on the time of a file or on
the process that wrote it. A source of ADR 072 keeps its own check: its size and time, its
fingerprint, and the rule for growth.

The files of ADR 073 become entries. The first step of each command of the owner, in place of
the rename of `current.json` of ADR 073, does this:

- Each `offer-<id>.json` gets the name `entry-<id>.json`. When that name exists, the file gets
  the name of an entry with a new `<id>` that the backend makes.
- `current.json` gets the name of an entry with a new `<id>` that the backend makes.

When a rename fails, the command changes nothing more, and it says so in its answer, as in ADR
073. `list_autosaves` removes the temporary files that a write leaves, of an entry or of
`current.json`.

### The entry of the project

The page has one **entry of the project**: an `<id>`. The page makes each new `<id>` from 8
random bytes of `crypto.getRandomValues`. The entry of the project changes only at these
moments:

- At the start of the page, it is a new `<id>`.
- At the end of step 8 of an open or of a restore, it is the entry that the step chose (see
  "The open of a project file" and "Continue an entry").

A change of the identity of the project (ADR 072) does not change it. So Clear Timeline, the
removal of the last clip, and an Undo of either keep the same entry.

When the entry of the project changes, the written state of ADR 073 becomes "nothing" for a new
`<id>`, and "not known" for an entry that exists.

### The autosave state and the sync

The **autosave state** of the session takes the place of the recovery state of ADR 073:

- **Work to keep**: the sequence has one or more segments, or the project has a file and is
  modified. The state has these parts: the content of the project, the canonical path of its
  file or null, the revision of that file or null, its proposed path or null, and `saved`.
  `saved` is true when the project has a file and is not modified. A save that gives the file a new revision thus changes the state,
  and the next sync writes the entry again.
- **Nothing to keep**: each other case.

So a project with a file that is not modified has an entry when it has a segment.

The written state of ADR 073 is now what the entry of the project holds. When the page sends a
command for the entry of the project, the written state is "not known" until the answer of that
command. The sync sends one of these commands, or none, for the entry of the project:

- "Nothing to keep": `remove_autosave`, when the written state is not "nothing".
- "Work to keep": `write_autosave` with the `<id>`, the document, `file`, `fileRevision`,
  `proposedPath`, `saved`, and the number to keep. The command makes the entry when it does not exist.

Rules 1, 2 and 4 of ADR 073 stay. Rule 3 changes:

3. A state for which the page cannot make the document, or whose document the backend refuses,
   is a **refused state**, as in ADR 073. The backend leaves the entry as it was, and it answers
   "refused". While the autosave state is equal to the last refused state, the page takes it as
   "nothing to keep" in rules 1, 2 and 4, as ADR 073 does. So the sync removes the entry, as ADR
   073 removed `current.json`, because an old entry gives back another state than the session
   has. Rule 4 tries a failed removal again. One exception applies while no
   write to the entry succeeded since step 8 chose it, and the project did not close since then.
   Then the page takes the refused state as equal to the written state in rules 1, 2 and 4. So it puts no sync in the line and sends no command for that
   state, and the entry keeps the work that the open or the restore read. Each other rule of this record
   uses the autosave state itself, so a refused state with segments and no file is never stale,
   and the autosave never holds it.

After a save, the next sync writes or removes the entry for the state of the session. `saved` is
true in a written entry when the project then has the file and is not modified.

### A stale entry

The entry of the project is **stale** when both of these are true:

- The autosave does not hold the state of the session: a command for the entry runs, or the
  written state is not equal to the autosave state.
- The session keeps its work in another place: the autosave state is "nothing to keep", or the
  project has a file and is not modified. The file then holds the work of the session.

A stale entry can hold a state that the user dropped, undid, or saved over. The sync removes it
for "nothing to keep" and writes it again for a project with a file. When the sync cannot do this,
step 8 and the quit remove the entry (see "The entries to remove" and "A quit"). A project with
no file and with segments is never stale, because it keeps its work in no other place. So the
page never removes its entry as stale.

### The entries to remove

The page has a list of **entries to remove**. At the end of step 8 of an open or a restore, the
page adds the entry of the project that step 8 replaces, when one of these is true and step 4 did
not choose that entry:

- The user chose "Don't Save" for it in step 2.
- It is stale directly before the first change of step 8.

Step 8 also adds the entry that the user dropped with "Open Saved File" in step 4.

The page puts `remove_autosave` in the line for each `<id>` in the list. A removal that succeeds,
also for an entry that is already gone, takes the `<id>` out of the list. A removal that fails,
or that the process cannot do because it is not the owner, waits and goes in the line again, with
the waits of rule 4. The list ends with the page.

A Delete of the Autosaves dialog that the user confirmed adds its entry to the entries to remove
too (see "The Autosaves dialog").

Each `<id>` that the page adds to the entries to remove is a **discarded entry** for the life of
the page, also after its removal succeeded. Step 4, the match and the Autosaves dialog leave out each discarded
entry, so an answer that a command read before the removal does not offer it. A discarded entry is
never the entry of the project again.

### The autosave test

The **autosave test** stops a wait of rule 2 or rule 4 that runs for the sync, and puts a sync
in the line at once. It then waits until the line is empty, for 2 seconds at most.

The autosave **holds the work** when all of these are true at the end of the test:

- The line is empty. A command that still runs after 2 seconds thus fails the test.
- The autosave state is "work to keep", and it is not equal to the last refused state.
- The written state is equal to the autosave state.

A read of work to lose comes in the same step as the end of its test, with no wait between the
two.

### Work to lose

The quit and the open of a project now ask for **work to lose**, in place of the changes to save
of ADR 072. The project has work to lose in these two cases:

- It has a file, and it is modified.
- It has no file, the sequence has one or more segments, and the autosave does not hold the work
  after the autosave test. A process that is not the owner, a write that failed, a refused state
  and a command that runs for more than 2 seconds give this case.

Each read of work to lose runs the autosave test first. Clear Timeline keeps the changes to save
of ADR 072, and it runs no autosave test.

When the save prompt of a quit or of an open shows for a project with no file, it also says that
QuipClip could not autosave the work. When the quit asks because a trim still waits for its
result, the line says that in its place.

When the user answers "Don't Save" to a save prompt of a quit or of an open, the entry of the
project goes:

- In a quit, `confirm_quit` names the entry of the project (see "A quit").
- In the open of a project, the entry stays the entry of the project until step 8. A sync in
  that time writes it again with the state of the session. Step 4 does not choose it, and at the
  end of step 8 the page adds it to the entries to remove. When the open stops before step 8, the
  work stays in the session with its entry.

### A quit

The quit flow of ADR 072 and ADR 073 changes in these points:

- The pending In is not a loss of the quit. The quit dialog does not name it. Clear Timeline
  still names it.
- The project is a loss when it has work to lose. Each read of the losses first brings the main
  window forward, as the quit prompt does. It then waits for 2 seconds at most until a trim that
  the user released has its result. A trim gets its frame only while the window shows. When the trim
  still waits after that time, the project is a loss, as when the autosave test fails. Else the
  read runs the autosave test, in place of the wait for an empty line of ADR 073. When a save
  step runs at the end of either wait, the quit waits for it as ADR 072 says, with its answer to
  a failed save. Then it reads the losses again. A save that started and failed during either
  wait gets the same answer. The read that would quit tests again that no
  trim waits for its result, and calls `confirm_quit` in the same step, as in ADR 073.
- The answer to the save prompt holds only while the project has the identity and the content
  that the prompt showed. The quit guard of ADR 027 compares the identity alone. When the
  content changed, the project loss is not listed any more: the next read runs a new autosave
  test, and the quit asks again when the project has work to lose.
- `confirm_quit` carries `discardAutosaves`, a list of `<id>`. It names each entry to remove,
  also the entry of a Delete whose removal runs or failed. It names the entry of the project in
  two cases: when that entry is stale at the last read, and when the user chose "Don't Save" for
  the project in this flow and the answer still holds. With the token of the session, the backend
  removes these entries in step 2 of the end of the recovery (ADR 073), in place of
  `current.json`, with the same time of 1 second in all.
- `confirm_quit` removes no other entry. A quit that the user confirmed thus leaves each other
  entry.
- As in ADR 073, a write that reaches its rename after the end of the recovery does not give its
  file the name of the entry. A write that renamed before is removed in step 2 when its `<id>` is
  in the list.

### The open of a project file

The open of a project (ADR 072) changes in steps 2, 4 and 8.

**Step 2.** The step asks when the project has work to lose. The autosave test takes time, and a
save or another dialog can start in that time. So the step reads work to lose only at the end of
an autosave test that ended while no save step ran, and it tests for another dialog in that same
step. When a save step runs at the end of a test, the step waits for it, and it runs the test
again. After a save of the save prompt, the step runs the test again too. (Changed on
2026-12-23.) The step also asks when the subtitles have changes that no file has (ADR 095).

**Step 4.** `load_project` answers the document and the revision of the bytes that it read. The
step then sends `find_project_autosave` with the canonical path of the file. The
backend answers the summary of each entry whose `file` is that path, the newest first. The step
leaves out each discarded entry. After "Don't Save" in step 2, it also leaves out the entry of the
project, which step 8 then removes. An entry **is on this version** of the file when its
`fileRevision` is equal to the revision that `load_project` answered: the session that wrote it
had the bytes that the step read. The step then decides in this order:

1. An entry that is not `saved`, that is on this version, and that is not the entry of the
   project: the project dialog asks about the newest such entry. The entry holds changes that a
   session made after it opened or saved this version, so it is newer than the file. The dialog
   names the time of the entry. **Continue Autosave** is the primary button. **Open Saved File**
   is the discard button, because step 8 adds the entry to the entries to remove. **Cancel** stops
   the open, and it has the default focus (ADR 031).
   - Continue Autosave: the step reads the entry with `read_autosave`. From step 5 on, it uses
     the document of the entry, with the `path` of each source as its one candidate, as a restore
     does. In step 8 the project gets the file and its revision, and it is modified until the next
     save, as after an open in which the user located a file (ADR 072). The step chooses the
     entry.
   - Open Saved File: the step leaves that entry out, and it decides again with rules 2 to 4. Step
     8 adds the entry to the entries to remove.
2. Else, the entry of the project, when it is in the answer and is on this version: the step asks
   nothing, goes on with the document of the file, and chooses the entry.
3. Else, the newest entry that is `saved` and on this version: the step goes on with the document
   of the file, and it chooses the entry.
4. Else: the step goes on with the document of the file, and it chooses a new `<id>`. The same is
   true when the command failed, and in a process that is not the owner.

An entry of the file that is not on this version stays an entry of its own: it is the work of
another version of the file.

An open that Continue of the match prompt started has an **expected entry** (see "The match at an
import"). The step goes on as the restore of the expected entry (see "Continue an entry") when
one of these is true:

- The path that `load_project` answered is not the `file` of the expected entry.
- The expected entry is not on this version.
- The read of the file failed.

The restore reads the entry with `read_autosave`, and step 8 gives the project no file.

**Step 8.** Step 8 is one synchronous block (ADR 072). The page does not compare the states inside
it. At its end, the page adds the entry that step 8 replaces to the entries to remove when "The
entries to remove" says so. It then makes the chosen entry the entry of the project, and it puts
a sync in the line with no wait of rule 2. So no command carries a state from the middle of step
8, and the choice of step 4 is in the entry directly after the open.

### The match at an import

A request of videos (ADR 072, "One Open action": the Open action and a drop of videos) can
**match**. It matches when the sequence has no clip at the start of its turn in the line of the
imports. The export dialog does not match its added videos.

At the end of the import of a request that matches, the match holds when the sequence has only
the clips that the request added, in the order of the import, with no segment and no audio
override. The page then keeps the content of the project and the identifiers of those clips. It
sends `match_source_autosaves` with the sources of those clips. Each source has the path, the
size, the time and the fingerprint that `import_media` answered at this import. The page sends
these facts also when the media store keeps the facts of an earlier import of the same source
(ADR 072).

The backend answers the summary of each entry, the newest first, that has a source whose `path`
is one of the paths, when both checks pass for that path:

1. The file at that path still has the size and the time of its import, and it holds the
   fingerprint of its import.
2. The file holds the revision of the source of the entry: the check of a source (ADR 072) gives
   `Same` or `Grown`.

The backend opens the file once for the two checks. So a file that changed after its import
matches nothing, within the limits of the revision of ADR 072. For each entry with a `file`, the
backend also answers whether the project file **holds** the entry: the revision of the file now
is equal to the `fileRevision` of the entry. A process that is not the owner gets no entry. When the command fails with some entries,
the page uses the entries that it got.

The page leaves out the entry of the project, each discarded entry, and each entry with no
segment. When entries are left, the **match prompt** shows them. It shows only when the recovery
prompt of ADR 073 could show: no other dialog, no flow of the quit guard, no quit, and no trim.

The match holds only while the content of the project and the identifiers of the clips are the
ones that the page kept. When one changes, the page drops the answer, and it closes the prompt. A
Delete in the Autosaves dialog takes its entry out of the answer. Continue starts the open or
the restore with one more test, at two times: when its turn in the line of the imports starts,
and in step 2 with the read of work to lose. The content and the identifiers must be the ones
that the page kept. When they are not, the step stops and changes nothing.

The match prompt lists the entries. The newest is selected. **Continue** is the primary button,
and it has the default focus: the sequence has only the clips of the import, and no segment.
**Not Now** is the cancel button. It closes the prompt, and each entry stays.

- Continue for an entry that is `saved` and that its project file holds: the open of that
  project file (ADR 072, with the steps above), with the entry as its expected entry. When the
  file changed after the match, step 4 restores the entry in place of the file.
- Continue for each other entry: the restore of the entry (see "Continue an entry"). So a project
  file that holds other work than the entry, or that is gone, is not opened in place of the
  entry.

A later request that matches can show the prompt again.

### Continue an entry

The restore of ADR 073 now restores an entry. These parts change:

- Step 4 reads the entry with `read_autosave`.
- In step 8 the project has no file. Its proposed path is the `file` of the entry, or else its
  `proposedPath`. The step chooses the entry, so step 8 makes it the entry of the project with the
  written state "not known", and the next sync writes or removes it for the state of the session,
  with no wait. As in ADR 073, a restored entry with no segment has nothing to keep, so the sync
  removes it.
- The page sends no `finish_restore`.
- When the restore stops before step 8, the entry stays. No prompt shows again for it.

### The Autosaves dialog

The File menu of macOS and the File menu of the title bar get "Autosaves…" after "Save As…".
It does nothing in the cases in which the Open action does nothing (ADR 072).

The dialog lists the entries of `list_autosaves`, the newest first, without the entry of the
project and without the discarded entries. Each row shows the name of the project file of the
entry or a text for a project with no file, its time, its number of segments, and the names of
the files of its sources. When the list is not complete, the dialog lists the valid entries that
it got, as ADR 073 used the valid offers. It also says that some autosaves could not be read. When the
process is not the owner, or the list gave no entry because it failed, the dialog says that the
autosaves are not available now.

- **Restore** is the primary button. The dialog closes, and the restore of the selected entry
  starts (see "Continue an entry"). It restores an entry that is `saved` too, with no file.
- **Delete** is the discard button. It asks first, in a dialog whose Cancel has the default focus
  (ADR 031). Then the page adds the entry to the entries to remove, and the row goes. The removal
  runs with the retries of the entries to remove, and the quit names it while it did not succeed.
- **Close** is the cancel button.

### No prompt at the start

The page sends `start_recovery` at the start, and no other command. No recovery prompt shows at
the start. The work of an exit that did not ask is an entry. The match at an import and the
Autosaves dialog offer it.

### The number to keep

The **number to keep** is a preference of the application. The General tab of the settings
shows it as a choice of 5, 10, 20, 50 and 100. The default is 20. It is in web view storage, as
the timecode format (ADR 028), so a damaged settings file does not change it. Storage and the
relay of the preferences hold it as one of the decimal strings `"5"`, `"10"`, `"20"`, `"50"` and
`"100"`. A stored value that is not one of the five reads as 20. The relay carries it from the
Settings window to the main window, as it carries the timecode format. The main window sends the
value that it holds, as a number, with each `write_autosave`.

After a write that succeeded, the backend removes the oldest entries until the directory holds
that number of entries. It never removes the entry that the command wrote. When that entry has a
`file`, it never removes an entry that is not `saved` and has the same `file`, because such an
entry holds changes that no open chose to drop. Entries with the same time go in the order of
their `<id>`.

### Commands and permissions

These commands replace `list_recovery_offers`, `write_recovery`, `clear_recovery`,
`read_recovery`, `discard_recovery` and `finish_restore`. Only the main window has the permission
for them, as in ADR 073.

| Command                  | What it does                                                                   |
| ------------------------ | ------------------------------------------------------------------------------ |
| `list_autosaves`         | Removes the temporary files of a write and the entries that are not valid, and lists the summaries of the valid entries, the newest first. |
| `write_autosave`         | Validates the document, writes the entry of the `<id>`, and removes the oldest entries over the number to keep. |
| `remove_autosave`        | Removes the entry of the `<id>`. An entry that is already gone is a success.  |
| `read_autosave`          | Reads and validates the entry of the `<id>`. Answers its summary, its document and its candidates. |
| `match_source_autosaves` | Answers the summaries of the entries with a source that the file of an import holds, and whether the project file of each holds it. |
| `find_project_autosave`  | Answers the summaries of the entries of a project file, the newest first.     |

The **summary** of an entry is its `<id>`, its time, `file`, `fileRevision`, `proposedPath`,
`saved`, its number of segments, and the paths of its sources.

`load_project` and `save_project` (ADR 072) also answer the revision of the project file.

`find_project_autosave` and `match_source_autosaves` do not change the entry of the project or
its written state. So they do not wait in the recovery line, and the autosave test does not wait
for them. The backend takes its lock for the migration and the list of the entries, and it reads
the files of the videos and of the projects after it releases the lock. A match that does not end shows no prompt.

`start_recovery` does not change. `confirm_quit` gets the optional argument `discardAutosaves`.

`write_autosave` and `remove_autosave` answer the two facts of ADR 073: whether the process is
the owner, and what the entry holds after the command. No command takes a path of an entry from
the page. The backend makes each such path from the data directory and an `<id>` of the right
form.

Each text of the match prompt, the question of step 4, the Autosaves dialog, the line of the save
prompt and the preference has a message in each catalog (ADR 011).

## Rejected alternatives

- **Each entry as a plain `.qcproj` file.** The file, the time and `saved` would need a second
  file, and two files cannot change as one step.
- **Entries in the cache directory.** The cache holds files that the application can make again
  (ADR 057). An entry is work of the user.
- **n versions of one work.** The user chose the last n works.
- **A prompt at the start.** The user chose the match at an import.
- **A match when the sequence has clips.** Continue replaces the sequence. A sequence with clips
  can be work.
- **An `<id>` that the backend makes for a new entry.** A write can rename its file and then give
  its answer late. A quit in that time would not know the `<id>` to remove.
- **A new entry at each change of the identity.** An Undo of Clear Timeline would write a second
  entry with the same work, and the copies would push other works out.
- **A restore with the project file for each entry.** The reason of ADR 073 stays: an entry can be
  older than the project file. Only step 4 of the open binds the file, because the step read that
  file and compared the revisions.
- **Keep the entry after "Don't Save".** The next open of the project file would offer the changes
  that the user dropped.
- **The number to keep in the settings file.** It would need a new schema version of the settings
  (ADR 013) for one preference of the application.

An open by an MCP client cannot select an autosave for the user
(ADR 121). The user can still open it in the editor.

## Consequences

- A quit and the open of a project ask nothing for the work of a project with no file while the
  autosave holds it. They ask when the autosave test fails: in a process that is not the owner,
  after a write that failed or that the backend refused, and when a command runs for more than 2
  seconds.
- A quit drops a pending In with no question.
- A quit that the user confirmed leaves the entries that it does not name. As in ADR 073, an
  entry that the quit names stays when its removal needs more than 1 second, and when the page
  started again and has no token yet.
- The directory holds the number to keep of entries after each write, plus the entries that the
  rule of the same `file` keeps. A removal that fails leaves more.
- Clear Timeline and the removal of the last clip leave nothing to keep, so the sync removes the
  entry. An Undo that brings back work to keep writes the same entry again. After a crash, the
  work before Clear Timeline has no entry.
- As in ADR 073, a restored entry with no segment has nothing to keep, and the sync removes it.
- As in ADR 073, a change in the last second before a crash is not in the entry. So Open Saved
  File can leave the autosave when the application ends before the write directly after step 8.
- After "Don't Save" in an open, the entry stays until step 8. An exit that did not ask during
  the open leaves it.
- After "Don't Save", the entry of the project goes, so the next import of its video does not
  offer that entry. Another entry of the same project file, from an earlier open that did not bind
  it, can still offer the project file.
- In a process that is not the owner, and when `find_project_autosave` fails, the open of a
  project file does not ask. An entry of that file that is not saved stays an entry of its own.
  A later open of the file asks about it while it is on the version of the file. The Autosaves
  dialog lists it.
- An entry on an older version of a project file is not offered by the open of that file. Another
  process or another application that saved the file makes this case. The Autosaves dialog lists
  the entry.
- An open of a project file that step 4 does not bind to the entry of the project leaves that
  entry, unless the user chose "Don't Save" for it or it is stale. Two entries can then name the
  same `file`.
- After a write that failed, the entry holds an older state of the work than the session, or no
  entry exists when no write succeeded yet. After a refused state, the entry goes, as the recovery
  file of ADR 073 went. An entry that an open or a restore read stays until a write replaces it.
- A change of the content after "Don't Save" in a quit makes the quit ask again when the project
  has work to lose.
- Continue for a `saved` entry whose project file changed after the entry restores the entry with
  no file. A save that the user made in another process changes the file in this way too.
- The match needs the video at the path of its import. A video that moved does not match. The
  Autosaves dialog restores its entry, and the project dialog asks for the file.
- An FLV that grew matches. Continue opens it at the saved length (ADR 072).
- A Delete whose removal keeps failing until the quit, and in the second of the quit, leaves the
  entry. It shows again after the next start.
- A write can remove an entry that the match prompt or the Autosaves dialog shows. Its restore
  then fails, and the project dialog shows the error.
- The offers and the recovery file of ADR 073 become entries. They show in matches and in the
  Autosaves dialog, not at the start.
- An earlier build lists only `offer-<id>.json`. It does not read, remove or offer an entry.
- The entries hold paths of videos and of project files, as the recovery files did.
- `README.md` and `docs/architecture.md` must describe the autosave when the code is in.
