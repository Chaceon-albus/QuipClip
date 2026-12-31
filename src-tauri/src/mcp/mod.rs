//! The MCP service: with it, a program on this computer, such as an AI client, can talk to QuipClip
//! through the Model Context Protocol.
//!
//! The service is off when QuipClip starts. The user turns it on in the AI window, for this run of
//! the application only, and nothing on the disk remembers that. A close of the AI window leaves the
//! service on. It ends with the main window and with the application.
//!
//! # Access
//!
//! The service listens on the loopback interface alone. That does not keep other programs of this
//! computer or a web page in a browser away, so each request needs a random token, and a request
//! with another `Host` or with an `Origin` is refused (`http`). Each start and each rotation makes a
//! new token and ends the access of the old one (`access`). The token goes to the AI window alone,
//! and never into a status, an event, an error or the log.
//!
//! A start gives access to the project that is open in the main window at that moment, and it fails
//! when the main window names none. A rotation keeps that project. Another project needs another
//! start.
//!
//! That access is for reads of the project. The user can allow more at the start, each thing alone: the
//! pictures and the sound, the control of the playback, the edits of the segments, the export panel,
//! the files, the save of a copy, the speech recognition and the direct export
//! (`project::McpPermissions`). The choice is for all clients, a rotation keeps it, and nothing on the
//! disk remembers it. A client gets pictures and sound as data in an answer.
//!
//! The client names each file and each folder with an absolute path on this computer (`paths`). There
//! is no folder to choose at the start, and a permission alone opens each place that QuipClip can
//! reach (ADR 122). A save and a direct export make a new file and never replace one. The paths go
//! into no status, no event and no log.
//!
//! # Actions
//!
//! The page of the main window does each action, in the project and the revision that the client names,
//! and one time at most. It gets no request of a client whose access or connection has ended, or whose
//! time is over (`project`). An action that the page has started can still end after that. The page
//! keeps the edits of each access apart, by a random name that no client learns (`access`). The export
//! panel does nothing until the user confirms it. Only the direct export has no such confirmation, and
//! it has a permission of its own.
//!
//! A client can also pair with a code that the user gives it (`pairing`). It then gets a token of its
//! own, with the same rights and for the same project. Each stop and each rotation ends the tokens of
//! the paired clients too.
//!
//! # The parts
//!
//! - `service`: the start, the stop, the rotation and the status.
//! - `http`: the server, its limits and the checks of a request.
//! - `access`: the token, and the end of what it opens.
//! - `pairing`: the code for one client, and the clients that paired.
//! - `local`: the stream between two processes of one user, on which a client pairs.
//! - `bridge`: the program that an AI client starts, which pairs and passes the calls on.
//! - `tools`: what a client can call.
//! - `action`: the arguments, the permissions and the results of the tools that act.
//! - `workflow`: the tools for files, copies of the project, speech recognition and direct export.
//! - `paths`: the checks of the absolute paths of a client, and the list of a folder.
//! - `project`: the reads and the actions, which the page of the main window takes and answers.
//! - `media`: the limits of the decoder, and its files in the result of a tool.
//! - `decode`: the decoder, which makes pictures and sound with FFmpeg.
//!
//! The commands for the windows are in `commands::mcp`.

mod access;
mod action;
pub mod bridge;
mod decode;
mod http;
mod local;
mod media;
mod pairing;
pub(crate) mod paths;
mod project;
mod service;
mod tools;
mod workflow;

#[cfg(test)]
mod tests;

pub use pairing::PairingView;
pub use project::McpPermissions;
pub(crate) use project::ProjectRequests;
pub use service::{McpError, McpErrorCode, McpService, McpStatus};
