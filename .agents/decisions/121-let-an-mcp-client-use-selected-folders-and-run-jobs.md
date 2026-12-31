# 121. Let an MCP client use selected folders and run jobs

- Status: Accepted
- Date: 2026-12-31
- Deciders: capric98
- Amends: ADR 024, ADR 038, ADR 072, ADR 089, ADR 110, ADR 115, ADR 116, ADR 117, ADR 119
- Amended by: ADR 122

## Context

The user wants to start with an empty timeline and give a client a task
that ends with a file. The client needs a way to find the source, open
a project, recognize speech and run an export. A project can refer to a
file outside its own folder. A job can take longer than an MCP request.

## Decision

ADR 122 replaces the folder selection, the folder limits and the
relative paths below. The permissions, job rules and checks against
file replacement still apply.

Add four permissions to the AI window. Keep each permission off at
first. Apply each choice to all clients for one start of the server.
Keep the local connection and pairing rules of ADR 115 and ADR 117.

1. Permit a client to list files, import media and open project files
   in the input folder.
2. Permit a client to save a project in the output folder.
3. Permit a client to start speech recognition for one clip.
4. Permit a client to export to the output folder without a dialog.

The user selects the folders in a system dialog. Keep the folder
names in memory. Keep the file permissions of the web view unchanged
when the user selects a folder. Do not give the paths to a client in
a prompt, a status or a tool result.

### Files

Use paths relative to the input folder. List only folders, media and
project files. Check each component of a path before use. Refuse links
that can give access to a different location. Apply the same limits
to each source that the editor reads for a project.

Keep the checks of ADR 072. Stop an automatic open if it would discard
unsaved work or require a decision from the user. Do not select an
autosave or a replacement source for the user (ADR 089).

Keep the shared project ID for an open that the client requested and
the editor accepted. Advance the revision. Check the original project
and the grant before the change. A manual switch to another project
still ends access to the project (ADR 116).

Use a new file name directly in the output folder. Refuse an existing
name. Check again when publishing the completed file. A file that
appeared while the job ran must stay intact. Keep the existing rules
for a file that the user selects in a save dialog.

### Jobs

Apply the permission, project, revision and time checks of ADR 119
before accepting a new job. Give the client a job ID. The client can
ask for progress and the result, or request cancellation of an export
or a recognition. Check the project and the owner of the job. These
requests do not need the original revision. A job can change it.

Use the recognition of ADR 110 and the export queue of ADR 049.
Keep the progress and stop controls of the editor. Use an available
speech engine. Do not download a model for a client. Permit only
clients with permission to run exports to list presets. Start an export
with a copy of a preset. Check the options for this run. Accept no
command line from the client. Keep the checks of source revisions.

The permission to open export settings still gives no permission to
start an export. The two actions have different tools.

## Consequences

A client can learn relative file names. A saved project can contain
the local paths of its sources. An exported file can contain pictures
and sound even when the client cannot read media samples.

Jobs that the editor accepted can continue after a disconnect or a
stop of the server. After a restart, an import or an open from the
previous session cannot add sources or replace the project. A new
connection cannot control the jobs of an earlier connection. Clients
that use the same direct HTTP token share one owner.
