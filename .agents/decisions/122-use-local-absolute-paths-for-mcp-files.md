# 122. Use local absolute paths for MCP files

- Status: Accepted
- Date: 2026-12-31
- Deciders: capric98
- Amends: ADR 038, ADR 072, ADR 115, ADR 121

## Context

ADR 121 requires the user to select folders before the server starts.
A client can already have the paths of the source and the destination.
The sources of a project can also occupy different folders or drives.
The user wants to give the client a task without first selecting folders
in QuipClip.

## Decision

Remove the folder dialog and its command from the AI window (ADR 038).
Do not ask for folders when the server starts (ADR 115).
Keep the separate permissions of ADR 121 for one start of the server.
Keep each permission off by default. Before the start, tell the user
that the permissions apply across local folders.

Apply these rules to the file tools for both transports.

1. Require the absolute path of a local directory in `list_files`.
   Give the client the absolute paths of the listed folders, media
   files and project files.
2. Require an absolute local file path in `import_media` and
   `open_project`. Check each source of an opened project separately.
   Permit sources in other local folders. Keep the candidate order
   and the revision checks of ADR 072.
3. Require an absolute local path for a new file in `save_project`
   and `start_export`. Require an existing parent directory.
   Keep the checks of ADR 121 that prevent replacement of an existing
   file, including at publication.

Check the permission and the project before access to the file system.
Check the path and the file type. Reject network share names, device
paths and links that redirect access. Do not use the working directory
to complete a path. Keep the checks for unsaved work and the job rules
of ADR 121. Keep the manual actions of the editor unchanged.

## Consequences

Clients that used relative paths must now supply absolute paths.
The user can start the server with an empty timeline and give the
client paths in the task. A client with file access can learn local
paths from `list_files` and send them to its provider.

The application no longer limits a client to two folders. Each enabled
file operation can reach locations that the operating system permits
QuipClip to use. Only the file tools accept these paths. The project
reads of ADR 116 and the media reads of ADR 118 keep their limits.
