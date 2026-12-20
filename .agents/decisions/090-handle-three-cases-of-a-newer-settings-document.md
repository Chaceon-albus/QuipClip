# 090. Handle three cases of a newer settings document

- Status: Accepted
- Date: 2026-12-20
- Deciders: capric98
- Amends: ADR 038, ADR 041, ADR 088

## Context

The review of ADR 088 found three faults that existed before ADR 088. In each fault, the
settings document changes, and the window still acts on an older document.

### A write that a Restore or a Reset makes stale

The settings store of a window puts its requests in one queue (ADR 013). A save publishes its
document before Rust answers, so a later edit builds on that document. At the send, the store
replaces the revision of the document with the revision of the last document that Rust
confirmed. Without this re-base, Rust would refuse the second of two quick edits as a conflict.
A floor stops the re-base below a document that the window took from outside its own writes
(ADR 038). A document built below the floor goes out with its own revision, and Rust refuses it.

Restore Built-in Presets and Reset publish no document before Rust answers. Rust builds the
document of a Restore from the file, and the document of a Reset from fresh seeds. While one of
them is in flight, the store still shows the document from before it. A save that the window
starts in that time builds on that older document. The save waits in the queue, and the store
then re-bases it onto the document of the Restore or the Reset. The save thus replaces that
result with the older document. This order of events shows it for a Restore:

1. Copy B changes preset P and saves.
2. In copy A, the user restores the built-in presets. Rust reads the file, which holds the
   change of B, and writes the restored document.
3. Before the Restore answers, the user clears the FFmpeg path in copy A. The FFmpeg section
   builds its document from the document that the store shows, which is from before the
   Restore.
4. The store re-bases that document onto the revision of the Restore, and Rust writes it. The
   restored presets and the change of B are lost. Nothing tells the user.

The preset editor turns its own writes off while its Restore is in flight. The FFmpeg section
does not, so step 3 is possible. Reset shows only when no document loaded, so no section can
write during a Reset now.

### A save that adds a deleted preset to a full library

ADR 088 keeps a dirty draft whose preset another copy deleted, and a save adds that preset
again. The library holds at most `MAX_PRESETS` (100) presets. When the other copy also filled
the library, the save sends 101 presets. Rust refuses the document with `invalidSettings`, and
the window says that the settings file contains invalid values. The editor does not say why,
and Save stays on.

### A stored test result of other fields

Rust reads the settings file and returns the stored test result of each preset in it, by preset
id (ADR 041). The window shows a stored result while the fields that reach the test are equal in
the preset on screen and in the stored preset of the document of the window. The window reads
the stored results again when the revision of its document changes. The read is asynchronous.
Until it ends, the window shows the result of the old fields for the new fields.

For example, P has a passing stored result for libx264. Another window or another copy changes
the encoder of P to libx265. This window takes the new document. Its list row and its editor
show the pass for libx265 until the read ends. The merge of ADR 088 gives the same result in the
editor of a dirty draft.

The opposite order is possible too. Another copy writes the file and sends no event to this
copy. A read in this copy then returns the result of the newer fields of the file, and this copy
shows it for the older fields of its own document.

## Decision

### A write that a Restore or a Reset makes stale

When a Restore or a Reset succeeds, the store raises the floor to the revision of the document
that the request returned. A floor that is already higher stays. A save that waits in the queue
behind the Restore or the Reset, with a document built before the store published the result,
carries a lower revision. The save goes out with its own revision, Rust refuses it with
`settingsConflict`, and the store reads the file again, as for each conflict (ADR 013). A save
built on the published document of the Restore re-bases as before. A save that is in the queue
before the Restore or the Reset goes out before it, so the floor does not apply to it.

This rule raises the floor only for a Restore or a Reset that succeeds.

The Settings window shows the text of `settingsConflict` (ADR 088) for the refused save. A
later request of the window, such as a second Restore, can replace that outcome before it shows,
as the store does now for each request that a later one replaces (ADR 013). The text names
another window or another copy. Here, the change that the save would replace is a Restore of
this window. The order of events needs a write within the round trip of the Restore, so the text
does not change.

### A save that adds a deleted preset to a full library

When the document does not hold the preset of the draft and the library holds `MAX_PRESETS`
presets, Save is off. `saveDraft` refuses in that state, and it makes no write. The line beside
Save says why:

| Language           | Text                                                                                                                    |
| ------------------ | ----------------------------------------------------------------------------------------------------------------------- |
| English            | Limit of {{max}} presets reached. This preset is no longer in the list. Delete another preset before you save this one. |
| Simplified Chinese | 已达到 {{max}} 个预设的上限。此预设已不在列表中。请先删除另一个预设，再保存此预设。 |

The first sentence is `settings.preset.limitReached`, the text of Add and Duplicate at the limit.

When the draft also has field problems, the line shows this text. Each field problem already
shows at its field.

The prompt for unsaved changes (ADR 027) reads the same state, so its Save is off too. The user
can discard the draft, or stay in it.

### A stored test result of other fields

Rust adds to each entry of `preset_test_results` the preset of the settings file that gave the
entry (`preset`). The window computes the fingerprint of the fields that reach the test
(`presetTestFingerprint`) from that preset, and keeps it with the result. A stored result
applies to a preset only when that fingerprint is equal to the fingerprint of the preset. The
rule of ADR 041 still applies too. A result that Rust read for other tested fields than the
preset on screen therefore does not show. When a read returns a stored result for the current
fields, that result takes part again in the choice between the stored result and the tests of
the window (ADR 041).

An entry with a preset that does not have the shape of a preset (`isPreset`), or whose id is not
the id of the entry, makes the whole answer not valid, as an entry with a result that is not
valid does now. The window does not repeat the value checks of Rust, which validated the file
that it read.

The store also numbers each read of the stored results, and it tells whether a read is in
flight. The setup step of the export shows the test of its preset in a row. The row decides the
background test (ADR 041) only on a read that started after the row appeared, and it waits while
a read is in flight. Before this record, the row counted the reads that published, so a read
that started before the row appeared could decide. When the export dialog opens again during the
animation of its close, the row stays, and so do the decisions that it made.

A window starts a read for each new revision of its document while it watches the stored
results: the Settings window while it is open, and the main window while the row of the setup
step shows. A row that appears starts a read of its own. For a revision that arrives while the
row shows, the read starts (`subscribePresetTestSources`) in the same call in which the settings
store publishes the document, so the row sees the read in flight when it renders the new fields.
The row thus decides on the result of that read. Without the wait, the step
would test a preset whose new fields have a stored result, because the old result no longer
shows. Before this record, the step skipped the test of the new fields because the old result
showed.

The fingerprint compares the values of the fields, and Rust compares the arguments of the test.
Two values can give the same arguments: a preset that keeps the source sample rate tests at
48000 Hz, as a preset with 48000 Hz does. Such presets share one cache entry and have two
fingerprints. When the document of the window and the file differ only in such a field, the
stored result does not show until the window takes a document with the fields of the file.
While the difference lasts, the setup step can test the preset again when no test of the window
applies to the preset.

### What does not change

- The re-base of the overlapping saves of one window, and the floor for the documents of the
  other window (ADR 038).
- The text of `settingsConflict`.
- The limit of 100 presets, and the checks of Add and Duplicate.
- The cache file of the test results, the key of a stored result, and `test_preset`.
- The tests that a window runs. The window keeps each one by the fingerprint of the tested
  preset already.
- Rust checks the revision and replaces the file under a lock of one process (ADR 013). Two
  copies that write at the same moment can both pass the check, and the later write then
  replaces the earlier one. This record does not change that.

## Rejected alternatives

- **Turn the FFmpeg section off while a Restore is in flight.** It fixes only the writer that
  exists now. The floor in the store covers each writer.
- **Build the write of the FFmpeg path at the send, from the newest document.** It needs a new
  kind of write in the store, for one writer.
- **Let Rust refuse the 101st preset.** The message names the file, not the cause, and Save
  stays on.
- **Clear the stored result of a preset when its fields change in the document of the window,
  and keep the results by id only.** A read of a file that another copy wrote can still return
  the result of other fields. The preset in the entry covers that case too.

## Consequences

- A save that the user starts during a Restore that succeeds, on the document from before it,
  is refused. The error asks the user to apply it again. The error names another window or
  another copy, which is not the cause in this case.
- A dirty draft whose preset is gone from a full library can be saved only after another preset
  is deleted. A click on another preset first asks about the unsaved changes, and the Save of
  that prompt is off. A delete in another copy turns Save on only when this copy takes a newer
  document. The user can also discard the draft.
- Each entry of `preset_test_results` now holds a preset, so the answer is larger.
- During the read after a change of the tested fields, the list row, the editor and the setup
  step of the export do not show the result of the old fields. Before, they showed it.
- A field that does not change the arguments of the test, such as a source sample rate against
  48000 Hz, can hide a stored result while the document of the window and the file differ in it.
  The setup step can then test the preset again.
- New tests: a save built before a Restore, and one built before a Reset, that the store sends
  with its own revision; a save built on the restored document that re-bases; a failed Restore
  that leaves the floor; the Save state, `saveDraft` and the line beside Save for a deleted preset
  in a full library, and for one in a library with room; an entry whose preset has other fields
  than the preset on screen; an entry with a preset that is not valid; the setup step that waits
  for the read after a change of the tested fields, with a read that ends late; the setup step
  that opens again while a read of the opening before is in flight; and the Rust entry that
  holds the preset of the file.
