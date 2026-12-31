# 117. Pair an AI client with one editor

- Status: Accepted
- Date: 2026-12-30
- Deciders: capric98
- Amends: ADR 038, ADR 115, ADR 116
- Amended by: ADR 118, ADR 119, ADR 120, ADR 121

## Context

Each start of the server in ADR 115 gives the user a new token.
The port can also change. A user who connects directly must replace the
client configuration each time. A client can start before the editor.
The user can have several editors and several clients open at once.

The user wants to select the editor and give access with one prompt.
A prompt can stay in a chat history or go to a model provider.
The client must keep its configuration when the user changes projects.

## Decision

Keep direct HTTP access and the checks of ADR 115. Add a local MCP
server that the client starts with `--mcp-stdio`. This process is the
bridge. Its configuration contains the executable path and the argument.
It needs no port or secret. It starts without a window or a project.

The AI window can show a code and copy a prompt with a new code.
ADR 120 adds the bridge settings to the prompt. The client can save
these settings with permission from the user. The code stays separate.
The code has an instance ID and eight random digits. Use the ID to
address only that instance. Use a Unix domain socket on macOS and
a named pipe on Windows. Restrict the channel to the same local user.

The first successful use gives read access without a second confirmation.
(Changed on 2026-12-30.) The same code also gives the permissions
that the user chose for this start (ADR 118, ADR 119). Require the
connection ID for the actions too.
Accept a code once, for at most two minutes. Include time in sleep mode.
Check the elapsed time and the system clock. Limit the rate of attempts.
Discard the code after five wrong guesses or when the user requests a
new code. Count only codes in the correct format for this instance.
Exclude the eight most recent codes that are no longer valid.
The end of a code has no effect on an established connection.

Give each connection a separate random bearer token. Keep the token in
memory in the editor and the bridge. The client receives a connection ID.
Require this ID for each read through the bridge. Use the token for the
HTTP request to that editor. Apply the project limit of ADR 116 to every
connection. Window focus has no effect on the target.

Keep the local channel open for the life of the connection. Revoke access
when either end closes the channel. The user can disconnect one client.
End all connections when the user replaces the direct token or stops
the server. If the editor cannot open the local channel, direct HTTP
access can still work.

Keep the window permissions of ADR 038. Only the AI window can request
the bridge path, read or replace the code, list paired clients or
disconnect them. Keep credentials out of events, status messages and logs.

ADR 121 keeps the connection when the client opens an authorized
project. A different project that the user opens still needs a new code.

## Consequences

An application that can use the local channel and obtain the code can
use it before the intended client. The displayed client name comes from
the client. It gives no proof of identity.

Connections belong to the bridge process. Clients that share a bridge
between chats can use the same connections in those chats. A new bridge
needs a new code. If the user opens another project, restart the server
and use a new code to share it. Only direct HTTP clients need a new
configuration.

Under ADR 118, the user can also let clients read pictures and sound.
The same choice applies to each connection of this server.
