# 118. Read pictures and sound with MCP

- Status: Accepted
- Date: 2026-12-30
- Deciders: capric98
- Amends: ADR 116, ADR 117
- Amended by: ADR 119

## Context

The tools of ADR 116 give a client the text of subtitles and the
levels of the audio. A client needs pictures to find a change of scene.
It needs sound to identify what a person says or to check a cut.

The picture and sound can contain private information. A client can
send them to its model provider. A user who shares the project data
can want to keep the pictures and sound private.

## Decision

Give the user a separate choice in the AI window before the server
starts. Keep this permission off by default. Apply the choice to one
start of the server and to all its clients. A new token keeps the choice.
To change it, stop the server. This ends each connection (ADR 117).
Keep the project limit and the default reads of ADR 116.

Add three tools. Each tool needs the permission, the project ID, the
revision and the clip ID. Use milliseconds from the start PTS of the
source, as for subtitles. The client can read the whole source of the
clip, including parts outside the marked segments.

- `get_frame` gets one picture at or after the requested time.
- `sample_frames` gets up to six smaller pictures in the order of
  the requested times.
- `read_audio` gets up to 15 seconds from the effective audio stream
  (ADR 070). Use the time base of the source also for an audio project
  (ADR 109).

The main window identifies the source of a clip on the sequence.
It sends the path and the facts of that source to Rust in a private
answer. Keep this answer out of the public tools, events and logs.
Accept no file path or stream index from a client.

Rust uses the external FFmpeg of ADR 005. Check the revision of the
file. Limit the number of processes, the time and the size of the
result. Stop the work when access ends. Check the project and its
revision again before returning the result.

Return JPEG images and mono WAV audio as MCP content. Keep the media
in memory. Leave the preview, the playhead and the export queue alone.

## Consequences

A client can examine a recording without playback or a saved export.
The client must support the type of content that it asks for.
The pictures are samples. Their requested times do not give exact
edit points. Keep the source PTS for edits (ADR 002, ADR 052).

Repeated requests can give a client much of a recording. The limits
on a request control the cost of the work. They do not limit which
parts of that source the user shares.
