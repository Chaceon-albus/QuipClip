//! Why the transcribe worker stops before `finished`, and its diagnostics on stderr.

use std::fmt;
use std::io::{self, Write};

// The failure codes. The module comment of `speech::worker` explains each one.
pub(super) const INVALID_ARGUMENTS: &str = "invalidArguments";
#[cfg(windows)]
pub(super) const LIBRARY_LOAD_FAILED: &str = "libraryLoadFailed";
pub(super) const MODEL_LOAD_FAILED: &str = "modelLoadFailed";
pub(super) const READ_FAILED: &str = "readFailed";
pub(super) const INVALID_AUDIO: &str = "invalidAudio";
pub(super) const VAD_FAILED: &str = "vadFailed";
pub(super) const RECOGNITION_FAILED: &str = "recognitionFailed";
pub(super) const STDOUT_SETUP_FAILED: &str = "stdoutSetupFailed";

/// Why a recognition stopped before `finished`.
#[derive(Debug)]
pub(super) enum Stop {
    /// It failed, and the worker writes this as the last line.
    Failed(Failure),
    /// A write to stdout failed, and the worker writes nothing more.
    Output(io::Error),
}

impl From<Failure> for Stop {
    fn from(failure: Failure) -> Self {
        Self::Failed(failure)
    }
}

impl From<io::Error> for Stop {
    fn from(error: io::Error) -> Self {
        Self::Output(error)
    }
}

/// The code and the detail of a `failed` line.
#[derive(Debug, Clone)]
pub(super) struct Failure {
    pub(super) code: &'static str,
    pub(super) detail: String,
}

impl Failure {
    pub(super) fn new(code: &'static str, detail: impl Into<String>) -> Self {
        Self {
            code,
            detail: detail.into(),
        }
    }
}

/// Writes a diagnostic line to stderr. The parent keeps the end of stderr for the report of a
/// failure (ADR 085). A failed write is ignored: stderr is the last channel the worker has.
pub(super) fn diagnostic(message: fmt::Arguments<'_>) {
    let _ = writeln!(io::stderr().lock(), "speech worker: {message}");
}
