# 115. Connect AI tools to the running editor

- Status: Accepted
- Date: 2026-12-30
- Deciders: capric98
- Amends: ADR 038, ADR 084
- Amended by: ADR 117, ADR 120, ADR 121, ADR 122

## Context

The user wants to use an AI client of their choice with an open project.
The main window holds edits, selections and subtitles that a project file can omit.
Another instance of the editor cannot read this state from the file.

The same user can open two instances of QuipClip. The user wants to give a
client access to each instance separately. A fixed port lets only one instance
start its server. A web page or another local program can also send a request
to a local port.

## Decision

Use the Model Context Protocol (MCP). The Rust process hosts the server with
the official Rust SDK and Streamable HTTP. This keeps the listener in the
process that owns the windows. The client supplies the AI model.

Add the AI button after the volume slider in the transport bar (ADR 084).
Keep Play in the centre and keep the minimum width of the main window.
The button opens one separate window or brings that window forward.
The user can open it before they import media.

The AI window has the label `ai` and uses the same entry chunk as the other
windows (ADR 032). Keep the command permissions of ADR 038. Only the main
window can open the AI window. Both windows can read the server status.
Only the AI window can start or stop the server, read or replace the token,
or request its own close through the application command.
ADR 120 also lets this window request a change to its own height.

The server starts only when the user enables it. Bind to `127.0.0.1` with
port zero. The operating system assigns a free port to that listener.
Use the assigned port in the URL, the HTTP host check and the server name
in the client configuration. Never select an instance by window focus.

Check the HTTP host, reject browser origins and require a bearer token on
each request. Generate a random token at each start. Keep it in memory.
Keep the token out of events, status responses and logs.

Closing the AI window leaves the server in its current state. Replacing
the token or stopping the server revokes the old token. The server stops
when the main window closes. Each application run starts with the server off.

ADR 121 adds permissions for files, recognition and direct export.
The server keeps the selected folders for one start.
ADR 122 removes the folder selection. The server still keeps the
permissions for one start.

## Consequences

ADR 117 adds a local bridge. It retains this direct HTTP connection
and its checks. Each paired client gets a separate token.

Each instance has its own server and token. The port can change at each start.
The client needs the current address and token after a restart or a token change.
The user can copy a client configuration from the AI window. The copy
contains the token. Each holder of that token can use the enabled tools.
The client can send tool results to its model provider.

The server exposes named MCP tools. The client has no general access to
Tauri commands, the file system or the shell.
