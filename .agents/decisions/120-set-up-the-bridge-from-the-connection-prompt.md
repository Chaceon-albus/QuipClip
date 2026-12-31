# 120. Set up the bridge from the connection prompt

- Status: Accepted
- Date: 2026-12-31
- Deciders: capric98
- Amends: ADR 038, ADR 115, ADR 117

## Context

The user wants to connect a client with one prompt, also on the first
use. Some clients can add an MCP server with permission from the user.
Other clients need manual setup. The two methods of manual setup take
space in the AI window.

## Decision

Include the name `quipclip`, the transport `stdio`, the executable path
and the argument `--mcp-stdio` in the prompt. Tell the user that the
prompt includes the path. Keep the pairing code separate from these
settings. Keep the limits and the permissions of ADR 117.

Give the client these instructions in the prompt.

1. Check for an entry with the name `quipclip` in the client.
2. If there is no entry, ask the user before adding it to the personal
   settings. Keep the other entries.
3. If the path differs, ask the user before changing the entry or
   sending the code.
4. Use the code for `connect` only. Never save it in the settings.
   Use the connection ID to read the project.

Keep manual setup for the bridge and direct HTTP access in one section.
The bridge configuration needs no running editor service. Direct HTTP
access needs the current address and token (ADR 115).

Fit the height of the AI window to its content. Keep the window in
the work area of its display. Permit scrolling when the content does
not fit. Only the AI window can call `fit_ai_window`. The command
accepts a height and acts only on the window that calls it (ADR 038).

## Consequences

The prompt can expose the executable path in chat history. The path
can include the account name. QuipClip does not change client settings.
If setup takes longer than the life of the code, the user can copy
another prompt. The client can keep the entry.
