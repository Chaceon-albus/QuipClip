# 116. Give an MCP client read access to one project

- Status: Accepted
- Date: 2026-12-30
- Deciders: capric98
- Amended by: ADR 117, ADR 118, ADR 119, ADR 121

## Context

A client of the server in ADR 115 can ask for the state of the editor.
A file on disk can lack the latest edits. The user can edit the project,
open another project or replace the token between two requests. A list of
subtitles can have more entries than a client can use in one request.

## Decision

The main window is the only source of project data for the server.
It reads the same stores as the editor. The AI window controls access.
It receives no project data.

When the user starts the server, Rust asks the main window for the ID of
the open project. The ID is random and follows the project identity of
ADR 072. It does not contain a path. A new main page makes a new ID.
Start the server only if Rust gets this ID. Keep it until the server
stops, including when the user replaces the token.

Rust keeps the request with this project ID and a separate random
request ID. The event carries only the request ID. A listener in any
window can receive the event (ADR 038). Only the main window can take
the request and give the answer (ADR 094). It can take the request once.
Limit the number of requests that can wait and the time for each answer.
Discard an answer if the request expired or the user stopped access.

Use these tools for the first reads.

- `get_project` gives the clips, the media in use and the segments in
  export order. It also gives the selection, the pending In point and
  the playback state. Edit points keep the clip ID and the source PTS.
  A range includes its start and excludes its end (ADR 002, ADR 052).
- `read_transcript` returns a page of existing subtitles. The client can
  search the text. The times refer to the `startPts` of the media (ADR 091).
- `get_waveform` returns peak and RMS levels for part of an existing
  audio envelope (ADR 056). Use the effective audio stream of ADR 070.

Limit the size of a page and of a result. Give the client no file path
or system diagnostic. These reads start no jobs and change no edits.
ADR 118 adds optional reads that run FFmpeg. They keep the project
and revision checks of this record.

Give each result the project ID and a revision. Change the revision when
the clips, source facts, segments, audio choices or subtitles change.
Undo and Redo also change it. Playback, the selection, the pending In
point and the progress of a waveform job do not change it.

Require the project ID and revision for a transcript or waveform request.
Check them on a request for a project page if the client gives them.
Reject a read of another project or of an old revision.

(Added on 2026-12-30.) ADR 119 uses the same check for actions.
Each action needs its own permission.

ADR 121 makes one exception for a project that an authorized client
opens. A manual change to another project still requires a new grant.

## Consequences

The client can read unsaved changes. A client can repeat `get_project`
to get the new revision. If the user opens a different project and wants
to share it, the user must stop the server, start it again and update
the client configuration.
Under ADR 117, a client that uses the bridge needs only a new pairing
code after the restart.

The client can send project data, including subtitle text, to its model
provider. The AI window tells the user about this before the user
starts the server. Text from a project is data. The client must ignore
instructions in that text.
