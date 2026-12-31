# 119. Let an MCP client control the editor

- Status: Accepted
- Date: 2026-12-30
- Deciders: capric98
- Amends: ADR 052, ADR 116, ADR 117, ADR 118
- Amended by: ADR 121

## Context

A client can find a cut with the tools of ADR 116 and ADR 118.
The user also wants the client to show the cut, mark a segment and
prepare an export. These actions can change the work of the user.
A second client can use the same editor. The user can also make an
edit while a client prepares a request.

## Decision

Give the user three more choices in the AI window. As for the media
of ADR 118, keep each choice off by default. Apply the choices to all
clients for one start of the server. A pairing code gives the access
that the user chose. Keep the project limit of ADR 116.

- With playback control, `control_playback` can start or pause
  playback, step, go to a clip or seek in it. `select_segment`
  selects one segment. Use the controls of the editor.
- With access to edit segments, `edit_segment` can add a segment,
  change its bounds or name, delete it or change the export order.
  It can also undo or redo an edit under the rules below.
- With access to prepare an export, `open_export` opens the usual
  settings for all segments or the selection. The user chooses the
  destination and confirms the export in the editor. The client
  cannot give a path or start the export.

Require the project ID and revision for each action. Rust checks
the permission. It sets a time limit and identifies the access that
made the request. Give the action to the main window at most once.
The main window checks the time, project, revision and state of the
editor before it acts. Refuse an action that conflicts with work
in progress. The answer to a request for playback or export settings
tells the client if the editor accepted the request.

### Edits

Keep the clip ID and exact source PTS at each end (ADR 002).
Accept a new bound only on a clip with a known end. Keep the rules
of ADR 052 at a junction. Let an explicit Out be the known end of
the last clip too. It excludes that end. This exception changes no
key or drag in the editor.

Keep the rules for names and export order (ADR 065, ADR 066).
Make one change and one step in the history for each edit. Keep
the history as it is if the request fails or changes nothing.
Keep a pending In point for the user.

Mark each step of a client with the access that made it. Keep
this mark in memory only. A client can use Undo or Redo only when
the next step has its mark. Never skip a step. A paired connection
has its own mark. Clients that share a bridge connection or a
direct HTTP token share the same mark. The user can undo the
edits of any client in the editor.

ADR 121 adds a separate permission to start an export. The permission
for `open_export` still opens only the settings.

## Consequences

The user can let a client edit without sharing pictures or sound.
The client can change unsaved work without a second confirmation.
Playback and selection can change without a new revision.

A request that the editor accepted can take effect even if the
connection ends before the answer arrives. After a lost answer,
read the project again before deciding what to do. A new connection
cannot undo a step of the old one.
