# 088. Merge the changed fields of a preset draft onto a preset that another copy saved

- Status: Accepted
- Date: 2026-12-20
- Deciders: capric98
- Amends: ADR 013
- Amended by: ADR 090

## Context

QuipClip has no single-instance guard, so two copies can run at the same time. Each copy can
open its Settings window, and each Settings window can edit the same preset. In one copy, the
Settings window is the only editor of the fields of a preset. The main window writes only
`activePresetId` (ADR 024). Each write sends the whole document to the other window of the same
copy (ADR 038).

ADR 013 guards the settings file with a revision. Rust refuses a save that is built on an older
revision with `settingsConflict`. The settings store then reads the file again and shows the
error. The text of that error says that the settings shown are now the ones on disk, and that the
user must apply the change again.

The preset editor (`presetLibraryController.ts`) holds a draft: a copy of the whole preset. While
the draft holds an unsaved edit (`dirty`), the controller ignores each new document from the
store (`syncFromSettings`), so that a document cannot replace the typing of the user. A save
replaces the stored preset with the whole draft (`updatePreset`). Restore Built-in Presets keeps a
dirty draft whole, and it discards a dirty draft whose preset the restored document does not
hold.

The review of ADR 087 found this order of events:

1. Copy A and copy B load the same settings file.
2. In copy A, the user renames preset P. The draft of A is dirty.
3. In copy B, the user changes another field of P, for example `defaultStreams`, and saves.
4. In copy A, the user saves. Rust refuses the save with `settingsConflict`, and the store of A
   reads the file again. The store now holds the change of B. The editor still shows the old
   draft, which does not hold that change.
5. In copy A, the user saves again. The save writes the whole draft over P, so the change of B is
   lost. Nothing tells the user.

This occurs for each field of a preset, not only for the field of ADR 087. Other orders give the
same loss without a conflict in the editor:

- The main window of copy A reads the file after step 3, and then writes `activePresetId`. Its
  document holds the change of B, and the Settings window of A takes that document.
- Restore Built-in Presets in copy A reads the file after step 3. When P is a preset that the
  user made, and not a seed, the document of the restore holds the change of B.

The user chose to merge by field: the editor keeps the fields that the user changed, takes the
other fields from the disk, and lets the user check the result before the next save.

## Decision

### The base of the draft

The controller keeps a copy of the stored preset that the draft started from. This record calls
that copy the base.

- A load of the draft sets the base to the loaded preset. A selection, a cancel, an add, a
  duplicate, and a document that arrives while the draft is clean load the draft.
- A save of the draft that succeeds sets the base to the preset in the document that the store
  returns for that save. Rust can normalize a value in that document, for example a frame rate of
  60/2 to 30/1, so the base is that document and not the draft that the save sent. An edit that
  the user made while the write was in flight stays in the draft, and the draft stays dirty, as
  now.
- Nothing else changes the base, except the merge below. A document that does not hold the preset
  of the draft keeps the base.

### When the controller applies the rule

The store publishes each document of a save before the write ends, with the status `saving`. Such
a document is not confirmed: the store rolls it back when the write fails. So the controller
applies the rule below only to a document that the store published with a status other than
`saving`. This record calls such a document confirmed.

The controller applies the rule at two times:

- When it gets a confirmed document from the store (`syncFromSettings`), and no write of the
  controller is in flight.
- When a write of the controller settles, no other write of the controller is in flight, and the
  newest document of the store is confirmed. A write is a save of the draft, a change of the
  default preset, a restore, an add, a duplicate or a delete. The controller then applies the
  rule to that document.

The second time covers a confirmed document that the store published while a write was in
flight. An example is a document of the main window that holds a change of another copy and
that the store publishes again when it rolls back a refused save. When the store is still
`saving` at that time, the confirmed document that the store publishes when it leaves `saving`
applies the rule.

### The rule

- A clean draft loads from the document when the preset of the document is not equal to the
  draft, or when the document does not hold the selected preset. A clean draft that is equal to
  the stored preset stays as it is. So a write of the controller, which now also applies the
  rule, does not close an open custom choice, clear the notes of an import, or rewrite the text
  of the gain field.
- A dirty draft whose preset the document holds is merged when that preset is not equal to the
  base. A dirty draft whose preset is equal to the base does not change.
- A dirty draft whose preset the document does not hold stays as it is, and the base stays. A
  save then adds the preset again, as `saveDraft` does now for a draft whose id the document does
  not hold. When the preset comes back in a later document, the merge compares against the base
  that stayed. While the document does not hold the preset, the editor disables each action
  that acts on the stored preset, such as Set as Default, and the controller refuses such an
  action. Save stays available. (Changed on 2026-12-20: Save is off while the library holds
  `MAX_PRESETS` presets, because the save must add the preset. A draft whose preset the
  document holds can still be saved at the limit, ADR 090.)

Restore Built-in Presets uses this rule in place of its own. It no longer keeps a dirty draft
whole, and it no longer discards a dirty draft whose preset is missing.

### The merge

The merge compares the draft and the base by merge unit:

- A merge unit is one top-level field of the preset, compared by value, nested values included.
  `id` is not a merge unit.
- Rust reduces a frame rate when it reads a saved document, for example 60/2 to 30/1. So two
  valid frame rates are equal when their ratios are equal. The merge, the check of a clean draft
  and the check of the base use this comparison, so that a value that only Rust reduced does not
  count as a change.
- `audioEncoder` and `audioBitrate` form one merge unit, because one action of the editor changes
  both: a lossless encoder removes the bitrate (ADR 023).
- A unit whose draft value is equal to its base value takes the value of the stored preset.
- A unit whose draft value is not equal to its base value keeps the draft value. When both copies
  changed the same unit, the draft value therefore stays.

The extra parameters field (ADR 040) can hold a text that is not yet in the draft. The text holds
both option lists whole, and its import can also change the fields that the text names, such as
`quality` for `-crf 18`. The user can still be typing that text when a document arrives.

- When a text becomes pending, the controller keeps a copy of the two option lists of the draft:
  the text base. A text becomes pending at the first change of the field after a load, an import
  or a merge that rendered the field.
- The merge does not import a pending text. The field keeps its text, its errors and its text
  base. The merge compares the draft without the text.
- An import of a pending text (when the field applies it, and at the start of a save, as now)
  imports the text into the draft, as now. Its checks and its notes therefore use the draft. Each
  field that the text names takes the value of the text.
- For each option list, when the list of the text is equal to that list of the text base, the
  text did not change the list. The draft then keeps the list that it held before the import. So
  a list that a merge took from the disk while the text was pending stays.
- Without a pending text, the field shows the text of the merged draft, and its errors and notes
  clear, as a load clears them.

With no merge while the text is pending, the lists of the draft are equal to the lists of the
text base, so an import gives the draft of today.

The text of the gain field follows the gain. When `audioGainTenthsDb` takes the stored value, the
field shows the stored gain again, as a load of the draft shows it.

A unit that takes the stored value also resets the choices of the editor for that unit, as a load
of the draft resets them: the custom video encoder, the custom audio encoder, the custom
resolution, the custom frame rate and the custom pixel format.

After the merge:

- The base becomes a copy of the stored preset.
- The editor checks the merged draft again (`validatePresetFields`). A merged pair that the editor
  refuses shows its issue. An example is MOV from one copy and FLAC from the other (ADR 023).
- The draft stays dirty, and the controller does not save. When the merged draft is equal to the
  stored preset and no text of the extra parameters field is pending, the draft becomes clean.

A draft that becomes clean ends the unsaved state. A switch of the preset or a close of the
window that the prompt for unsaved changes (ADR 027) held back after a refused save does not run
by itself. The user repeats it, and it then runs with no prompt.

### The text of the conflict

The text of `settingsConflict` changes. The old text promised that the settings shown come from
the disk. The error shows before the store reads the file again, and that read can fail. The old
text also asked the user to apply each change again, also a change that the merge already kept.

| Language | Text |
| --- | --- |
| English | Another window or another copy of QuipClip saved the settings after this copy loaded them. QuipClip did not save your change, so that it does not replace the other change. Check the settings. If your change is not there, apply it again. If the preset that you tried to save still has unsaved changes, check them before you save it again. |
| Simplified Chinese | 在此副本加载设置之后，另一个窗口或另一个 QuipClip 副本保存了设置。QuipClip 未保存您的更改，以免它覆盖另一处更改。请检查当前设置。如果其中没有您的更改，请重新应用。如果您刚才尝试保存的预设仍有未保存的更改，请核对后再保存。 |

The advice about unsaved changes names the preset that the user tried to save. A conflict of
another write, such as a delete, does not ask the user to save a dirty draft, because that save
would add the preset again.

The Settings window shows this text. The export setup step shows a settings error only while it
has no settings document, so it does not show this text after a refused write.

### What does not change

- A save still builds the document from the newest document of the store. It replaces only the
  preset of the draft, so `activePresetId`, the FFmpeg path and the other presets come from that
  document.
- Rust, the revision rule of ADR 013, the re-read after a conflict, and the store do not change.
- The prompt for unsaved changes (ADR 027) does not change.

## Rejected alternatives

- **Load the draft from the disk after a conflict.** The old text of the conflict asked for
  this, but the user then loses every unsaved edit. The user chose the merge.
- **A dialog that asks the user to keep or discard the edits.** The user chose the merge, which
  needs no new dialog.
- **Merge only at the save, with no merge of the shown draft.** The user would save a merged
  preset that the editor never showed.
- **The other copy wins a unit that both copies changed.** The user is about to save the draft,
  and the editor shows the value of the user. The user can see the result before the save.
- **Apply the rule only after a conflict.** A document of the main window or of a restore can
  hold the change of another copy with no conflict in the editor.

## Consequences

- When both copies change the same unit, the next save keeps the value of this copy, and the
  value of the other copy for that unit is lost. The editor shows the merged result before that
  save.
- A preset that the other copy deleted comes back when this copy saves its draft. (Changed on
  2026-12-20: when the library already holds `MAX_PRESETS` presets, Save is off until a preset is
  deleted, ADR 090.)
- The controller reads the status of the store, so a document that the store publishes during a
  save does not change the draft until the store confirms or rolls it back.
- `reportError` of the store sets the status `error` and keeps the document. When it runs during
  a save, the controller takes the document of that save as confirmed. The store calls it when
  the dialog of the FFmpeg path fails. This record does not change it.
- When both copies make the same edit, the refused save of this copy can end with a clean draft.
  The prompt for unsaved changes then closes, because no unsaved change remains.
- New tests: the order of events in the context, with two controllers and two stores on one
  document with a revision check, where each copy edits and saves through its own controller; a document of the main window that holds the change of another
  copy, also one that arrives while a save is in flight; a restore over a dirty draft; a document published
  with the status `saving` that the store then rolls back; each merge unit; the coupled encoder
  and bitrate; a pending text during a merge, then its import, also a text that does not import
  until the user completes it; the text of the gain field; the custom choices; a deleted preset, also one that comes back; a clean
  draft after the merge; and an edit made while a save is in flight.
